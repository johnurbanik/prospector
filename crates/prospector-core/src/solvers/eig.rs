//! Kernel 2: Active elicitation — BED-LLM answer-space Expected Information Gain and
//! ClarifyGPT / MINT behavioral-divergence stopping.
//!
//! - **BED-LLM** (Choudhury et al. 2025): maintain a particle set of hypotheses `H`, filter it for
//!   consistency with the full interaction history, and score each candidate question `q` by the
//!   *answer-space* EIG `I(A; H) = H(A) - E_h[H(A | h)]`, where `p(a) = sum_h p(h) p(a | h, q)`.
//! - **ClarifyGPT / MINT**: stop asking when every surviving hypothesis induces the *same*
//!   winning plan (behavioral equivalence); asking further only refines irrelevant beliefs.
//!   We additionally report the decision-relevant gain `I(A; Plan)` so questions that cannot
//!   change behavior are never recommended.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hypothesis {
    pub id: String,
    pub prior: f64,
    /// question id -> (answer -> likelihood p(a | h, q)). Missing questions are treated as
    /// maximally uninformative (uniform over the answers other hypotheses predict).
    #[serde(default)]
    pub answer_model: BTreeMap<String, BTreeMap<String, f64>>,
    /// Signature of the plan this hypothesis would compile to (behavioral equivalence class).
    #[serde(alias = "plan")]
    pub winning_plan: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateQuestion {
    pub id: String,
    #[serde(default = "unit_cost")]
    pub cost: f64,
}

fn unit_cost() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub question_id: String,
    pub answer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ElicitationConfig {
    /// Hypotheses whose likelihood of any observed answer falls below this are filtered out.
    pub min_likelihood: f64,
    /// Halt when the probability mass outside the majority plan is at most this.
    pub divergence_tolerance: f64,
    /// Questions with decision-relevant gain below this (bits) are not recommended.
    pub min_plan_eig_bits: f64,
}

impl Default for ElicitationConfig {
    fn default() -> Self {
        Self {
            min_likelihood: 1e-9,
            divergence_tolerance: 0.0,
            min_plan_eig_bits: 1e-6,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionScore {
    pub question_id: String,
    pub cost: f64,
    pub answer_entropy_bits: f64,
    pub expected_conditional_entropy_bits: f64,
    /// `H(A) - E[H(A|H)]`.
    pub eig_bits: f64,
    /// `I(A; Plan)`: how much the answer is expected to tell us about the winning plan.
    pub plan_eig_bits: f64,
    pub eig_per_cost: f64,
    pub answer_distribution: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoppingDecision {
    pub halt: bool,
    pub reason: String,
    pub plan_mass: BTreeMap<String, f64>,
    /// 1 - mass of the most probable plan.
    pub divergence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationStep {
    /// Surviving hypothesis ids with posterior weights.
    pub surviving: Vec<(String, f64)>,
    pub ranked: Vec<QuestionScore>,
    pub recommended: Option<String>,
    pub stopping: StoppingDecision,
}

fn entropy_bits<'a>(probs: impl IntoIterator<Item = &'a f64>) -> f64 {
    probs
        .into_iter()
        .filter(|&&p| p > 0.0)
        .map(|&p| -p * p.log2())
        .sum()
}

/// Normalized likelihood table p(a | h, q) for every hypothesis, over the joint answer space.
fn likelihoods(hyps: &[Hypothesis], question: &str) -> (Vec<String>, Vec<Vec<f64>>) {
    let answers: Vec<String> = hyps
        .iter()
        .filter_map(|h| h.answer_model.get(question))
        .flat_map(|m| m.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let k = answers.len();
    let table = hyps
        .iter()
        .map(|h| match h.answer_model.get(question) {
            Some(m) => {
                let row: Vec<f64> = answers
                    .iter()
                    .map(|a| m.get(a).copied().unwrap_or(0.0).max(0.0))
                    .collect();
                let s: f64 = row.iter().sum();
                if s > 0.0 {
                    row.into_iter().map(|v| v / s).collect()
                } else {
                    vec![1.0 / k as f64; k]
                }
            }
            None => vec![1.0 / k.max(1) as f64; k],
        })
        .collect();
    (answers, table)
}

/// Consistency filter + Bayesian reweighting against the full history.
/// Returns posterior weights aligned with `hyps` (zero for filtered hypotheses).
pub fn posterior_weights(
    hyps: &[Hypothesis],
    history: &[Observation],
    min_likelihood: f64,
) -> Result<Vec<f64>, String> {
    if hyps.is_empty() {
        return Err("Hypothesis set is empty.".into());
    }
    if hyps.iter().any(|h| !h.prior.is_finite() || h.prior < 0.0) {
        return Err("Hypothesis priors must be finite and non-negative.".into());
    }
    let mut w: Vec<f64> = hyps.iter().map(|h| h.prior).collect();
    for obs in history {
        let (answers, table) = likelihoods(hyps, &obs.question_id);
        let idx = answers.iter().position(|a| *a == obs.answer);
        for (wi, row) in w.iter_mut().zip(&table) {
            let lik = idx.map_or(0.0, |i| row[i]);
            if lik < min_likelihood {
                *wi = 0.0;
            } else {
                *wi *= lik;
            }
        }
    }
    let total: f64 = w.iter().sum();
    if total <= 0.0 {
        return Err("No hypothesis is consistent with the interaction history.".into());
    }
    Ok(w.into_iter().map(|v| v / total).collect())
}

/// Answer-space EIG and plan-relevant EIG of one question under weights `w`.
pub fn score_question(hyps: &[Hypothesis], w: &[f64], q: &CandidateQuestion) -> QuestionScore {
    let (answers, table) = likelihoods(hyps, &q.id);
    let k = answers.len();
    let mut p_a = vec![0.0f64; k];
    let mut cond = 0.0;
    let mut plan_joint: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for ((h, &wi), row) in hyps.iter().zip(w).zip(&table) {
        if wi <= 0.0 {
            continue;
        }
        cond += wi * entropy_bits(row);
        let pj = plan_joint
            .entry(h.winning_plan.as_str())
            .or_insert_with(|| vec![0.0; k]);
        for a in 0..k {
            p_a[a] += wi * row[a];
            pj[a] += wi * row[a];
        }
    }
    let h_a = entropy_bits(&p_a);
    let h_a_given_plan: f64 = plan_joint
        .values()
        .map(|joint| {
            let mass: f64 = joint.iter().sum();
            if mass <= 0.0 {
                return 0.0;
            }
            let c: Vec<f64> = joint.iter().map(|v| v / mass).collect();
            mass * entropy_bits(&c)
        })
        .sum();
    let eig = (h_a - cond).max(0.0);
    let plan_eig = (h_a - h_a_given_plan).max(0.0);
    let cost = if q.cost > 0.0 { q.cost } else { 1.0 };
    QuestionScore {
        question_id: q.id.clone(),
        cost,
        answer_entropy_bits: h_a,
        expected_conditional_entropy_bits: cond,
        eig_bits: eig,
        plan_eig_bits: plan_eig,
        eig_per_cost: eig / cost,
        answer_distribution: answers.into_iter().zip(p_a).collect(),
    }
}

/// ClarifyGPT / MINT behavioral-divergence check over surviving hypotheses.
pub fn behavioral_divergence(hyps: &[Hypothesis], w: &[f64], tolerance: f64) -> StoppingDecision {
    let mut plan_mass: BTreeMap<String, f64> = BTreeMap::new();
    for (h, &wi) in hyps.iter().zip(w) {
        if wi > 0.0 {
            *plan_mass.entry(h.winning_plan.clone()).or_insert(0.0) += wi;
        }
    }
    let top = plan_mass.values().copied().fold(0.0f64, f64::max);
    let divergence = (1.0 - top).max(0.0);
    let halt = plan_mass.len() <= 1 || divergence <= tolerance;
    let reason = if plan_mass.len() <= 1 {
        "All surviving hypotheses induce the same winning plan: further probing cannot change behavior."
            .to_string()
    } else if halt {
        format!("Residual plan divergence {divergence:.4} is within tolerance {tolerance}.")
    } else {
        format!(
            "{} behaviorally distinct plans remain (divergence {divergence:.4}).",
            plan_mass.len()
        )
    };
    StoppingDecision {
        halt,
        reason,
        plan_mass,
        divergence,
    }
}

/// One BED-LLM turn: filter, check stopping, rank unasked questions, recommend the best
/// decision-relevant probe (or none, which means: stop, or route to a spike/scout).
pub fn plan_next_probe(
    hyps: &[Hypothesis],
    questions: &[CandidateQuestion],
    history: &[Observation],
    cfg: ElicitationConfig,
) -> Result<ElicitationStep, String> {
    let w = posterior_weights(hyps, history, cfg.min_likelihood)?;
    let mut stopping = behavioral_divergence(hyps, &w, cfg.divergence_tolerance);
    let asked: BTreeSet<&str> = history.iter().map(|o| o.question_id.as_str()).collect();
    let mut ranked: Vec<QuestionScore> = questions
        .iter()
        .filter(|q| !asked.contains(q.id.as_str()))
        .map(|q| score_question(hyps, &w, q))
        .collect();
    // Rank by decision-relevant (plan) information gain per unit cost first:
    // a question that mostly resolves plan-irrelevant noise must not outrank
    // one that settles which plan wins. Total EIG breaks ties.
    let plan_per_cost = |s: &QuestionScore| s.plan_eig_bits / s.cost.max(f64::MIN_POSITIVE);
    ranked.sort_by(|a, b| {
        plan_per_cost(b)
            .total_cmp(&plan_per_cost(a))
            .then(b.eig_per_cost.total_cmp(&a.eig_per_cost))
            .then(b.plan_eig_bits.total_cmp(&a.plan_eig_bits))
            .then(a.question_id.cmp(&b.question_id))
    });
    let recommended = if stopping.halt {
        None
    } else {
        ranked
            .iter()
            .find(|s| s.plan_eig_bits >= cfg.min_plan_eig_bits)
            .map(|s| s.question_id.clone())
    };
    if !stopping.halt && recommended.is_none() {
        stopping.reason.push_str(
            " No remaining question discriminates between plans: route to a scout or spike.",
        );
    }
    let surviving = hyps
        .iter()
        .zip(&w)
        .filter(|(_, wi)| **wi > 0.0)
        .map(|(h, wi)| (h.id.clone(), *wi))
        .collect();
    Ok(ElicitationStep {
        surviving,
        ranked,
        recommended,
        stopping,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det(pairs: &[(&str, &str)]) -> BTreeMap<String, BTreeMap<String, f64>> {
        pairs
            .iter()
            .map(|(q, a)| (q.to_string(), BTreeMap::from([(a.to_string(), 1.0)])))
            .collect()
    }

    fn hyp(id: &str, plan: &str, answers: &[(&str, &str)]) -> Hypothesis {
        Hypothesis {
            id: id.into(),
            prior: 1.0,
            answer_model: det(answers),
            winning_plan: plan.into(),
        }
    }

    fn q(id: &str) -> CandidateQuestion {
        CandidateQuestion { id: id.into(), cost: 1.0 }
    }

    fn world() -> Vec<Hypothesis> {
        // 4 hypotheses; q_split halves them (1 bit) and aligns with the plan;
        // q_color also halves them but is plan-irrelevant; q_const is uninformative.
        vec![
            hyp("h1", "lora", &[("q_split", "yes"), ("q_color", "red"), ("q_const", "x")]),
            hyp("h2", "lora", &[("q_split", "yes"), ("q_color", "blue"), ("q_const", "x")]),
            hyp("h3", "ble", &[("q_split", "no"), ("q_color", "red"), ("q_const", "x")]),
            hyp("h4", "ble", &[("q_split", "no"), ("q_color", "blue"), ("q_const", "x")]),
        ]
    }

    #[test]
    fn answer_space_eig_matches_closed_form() {
        let hs = world();
        let w = vec![0.25; 4];
        let split = score_question(&hs, &w, &q("q_split"));
        assert!((split.eig_bits - 1.0).abs() < 1e-12);
        assert!((split.plan_eig_bits - 1.0).abs() < 1e-12);
        let color = score_question(&hs, &w, &q("q_color"));
        assert!((color.eig_bits - 1.0).abs() < 1e-12);
        assert!(color.plan_eig_bits.abs() < 1e-12);
        let c = score_question(&hs, &w, &q("q_const"));
        assert!(c.eig_bits.abs() < 1e-12);
    }

    #[test]
    fn noisy_answers_reduce_eig() {
        let mut hs = world();
        hs[0].answer_model.insert(
            "q_noisy".into(),
            BTreeMap::from([("yes".into(), 0.9), ("no".into(), 0.1)]),
        );
        hs[2].answer_model.insert(
            "q_noisy".into(),
            BTreeMap::from([("yes".into(), 0.1), ("no".into(), 0.9)]),
        );
        let w = vec![0.5, 0.0, 0.5, 0.0];
        let s = score_question(&hs, &w, &q("q_noisy"));
        let h = |p: f64| -p * p.log2() - (1.0 - p) * (1.0 - p).log2();
        assert!((s.eig_bits - (1.0 - h(0.9))).abs() < 1e-12);
    }

    #[test]
    fn plan_next_probe_prefers_decision_relevant_question_and_stops() {
        let hs = world();
        let qs = vec![q("q_color"), q("q_split"), q("q_const")];
        let step = plan_next_probe(&hs, &qs, &[], ElicitationConfig::default()).unwrap();
        assert!(!step.stopping.halt);
        assert_eq!(step.recommended.as_deref(), Some("q_split"));
        assert_eq!(step.surviving.len(), 4);

        let hist = vec![Observation {
            question_id: "q_split".into(),
            answer: "yes".into(),
        }];
        let step = plan_next_probe(&hs, &qs, &hist, ElicitationConfig::default()).unwrap();
        assert_eq!(step.surviving.len(), 2);
        assert!(step.stopping.halt);
        assert_eq!(step.recommended, None);
        // q_color still has 1 bit of EIG but zero plan relevance.
        let color = step.ranked.iter().find(|s| s.question_id == "q_color").unwrap();
        assert!((color.eig_bits - 1.0).abs() < 1e-12);
        assert!(color.plan_eig_bits.abs() < 1e-12);
        assert!(!step.ranked.iter().any(|s| s.question_id == "q_split"));
    }

    #[test]
    fn irrelevant_questions_route_to_spike_and_inconsistent_history_errors() {
        let hs = world();
        let step = plan_next_probe(&hs, &[q("q_color")], &[], ElicitationConfig::default()).unwrap();
        assert!(!step.stopping.halt);
        assert_eq!(step.recommended, None);
        assert!(step.stopping.reason.contains("spike"));

        let bad = vec![Observation {
            question_id: "q_split".into(),
            answer: "maybe".into(),
        }];
        assert!(plan_next_probe(&hs, &[], &bad, ElicitationConfig::default()).is_err());
    }

    #[test]
    fn divergence_tolerance_allows_early_stop() {
        let mut hs = world();
        hs[2].prior = 0.02;
        hs[3].prior = 0.0;
        hs[0].prior = 0.49;
        hs[1].prior = 0.49;
        let cfg = ElicitationConfig {
            divergence_tolerance: 0.05,
            ..ElicitationConfig::default()
        };
        let w = posterior_weights(&hs, &[], cfg.min_likelihood).unwrap();
        let d = behavioral_divergence(&hs, &w, cfg.divergence_tolerance);
        assert!(d.halt);
        assert!((d.divergence - 0.02).abs() < 1e-12);
    }
    #[test]
    fn plan_settling_question_outranks_higher_noise_eig_question() {
        // q_noise distinguishes hypotheses within plans (total EIG ~1.6 bits)
        // but only partially settles the plan (plan EIG ~0.8 bits); q_plan
        // settles the plan outright (total = plan EIG = 1 bit). Ranking must
        // recommend q_plan, not the higher-raw-EIG noise question.
        let hyp = |id: &str, plan: &str, noise: BTreeMap<String, f64>, plan_ans: &str| {
            let mut answer_model: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
            answer_model.insert("q_noise".into(), noise);
            answer_model.insert(
                "q_plan".into(),
                BTreeMap::from([(plan_ans.to_string(), 1.0)]),
            );
            Hypothesis {
                id: id.into(),
                prior: 1.0,
                answer_model,
                winning_plan: plan.into(),
            }
        };
        let hs = vec![
            hyp("h1", "plan_a", BTreeMap::from([("n1".into(), 0.8), ("z".into(), 0.2)]), "yes"),
            hyp("h2", "plan_a", BTreeMap::from([("n2".into(), 0.8), ("z".into(), 0.2)]), "yes"),
            hyp("h3", "plan_b", BTreeMap::from([("n3".into(), 0.8), ("z".into(), 0.2)]), "no"),
            hyp("h4", "plan_b", BTreeMap::from([("n4".into(), 0.8), ("z".into(), 0.2)]), "no"),
        ];
        let qs = vec![
            CandidateQuestion { id: "q_noise".into(), cost: 1.0 },
            CandidateQuestion { id: "q_plan".into(), cost: 1.0 },
        ];
        let step = plan_next_probe(&hs, &qs, &[], ElicitationConfig::default()).unwrap();
        let noise = step.ranked.iter().find(|s| s.question_id == "q_noise").unwrap();
        let plan = step.ranked.iter().find(|s| s.question_id == "q_plan").unwrap();
        assert!(noise.eig_bits > plan.eig_bits, "repro needs noise EIG higher: {noise:?} vs {plan:?}");
        assert!(plan.plan_eig_bits > noise.plan_eig_bits, "{plan:?} vs {noise:?}");
        assert_eq!(step.recommended.as_deref(), Some("q_plan"));
        assert_eq!(step.ranked[0].question_id, "q_plan");
    }

}
