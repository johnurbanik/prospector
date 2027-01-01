//! Run one deterministic solver and record what it found on a decision.
//!
//! The record is ordinary `derived` evidence. It cannot certify a numeric
//! input, commit a choice or approve an experiment (ADR 0003). A failed
//! verdict, or a changed finding under an owner's commitment, counts as new
//! counter-evidence and reopens the advice. Other results leave it alone.
use super::{Error, Result};
use prospector_core::decisions::{Decision, Fact, History, Kind, Patch, Status};
use prospector_core::solvers::{dsm, stnu};
use prospector_core::{dynamics, menu, models_disc, outranking, tail_bounds};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) const SOLVERS: [&str; 8] = [
    "options",
    "models",
    "schedule",
    "dsm",
    "dynamics",
    "outranking",
    "tail_bounds",
    "lines",
];

/// Shorthand keys, including the names `compare` already uses.
const SHORTHAND: [(&str, &str); 11] = [
    ("options", "options"),
    ("table", "options"),
    ("models", "models"),
    ("models_disc", "models"),
    ("schedule", "schedule"),
    ("schedules", "schedule"),
    ("dsm", "dsm"),
    ("dynamics", "dynamics"),
    ("outranking", "outranking"),
    ("tail_bounds", "tail_bounds"),
    ("lines", "lines"),
];

/// Keep the request in the record when it is small enough to replay from.
const MAX_REQUEST_BYTES: usize = 2048;
const MAX_SUMMARY_CHARS: usize = 600;
const SOURCE_PREFIX: &str = "prospector:verify/";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Passed,
    Failed,
    /// Sound, but it depends on an owner choice, a tear or missing evidence.
    Conditional,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Conditional => "conditional",
        }
    }
}

struct Outcome {
    output: Value,
    verdict: Verdict,
    summary: String,
    /// The part of the answer a decision relies on, such as the winner.
    finding: Value,
    certificate: Value,
}

pub(super) struct Verified {
    solver: String,
    request: Value,
    input_sha256: String,
    output_sha256: String,
    outcome: Outcome,
    fact_id: Option<String>,
    finding_changed: bool,
}

/// Rewrite `{"action":"verify","dsm":{...}}` as `solver` plus `input`.
pub(super) fn canonicalize(body: &mut Value) -> Result<()> {
    canonicalize_one(body)?;
    if let Some(ops) = body.get_mut("operations").and_then(Value::as_array_mut) {
        for (i, op) in ops.iter_mut().enumerate() {
            canonicalize_one(op).map_err(|e| {
                Error::from(format!(
                    "Batch failed at step {i} (verify): {} Zero changes were persisted.",
                    e.0["error"].as_str().unwrap_or_default()
                ))
            })?;
        }
    }
    Ok(())
}

fn canonicalize_one(op: &mut Value) -> Result<()> {
    if op["action"] != "verify" {
        return Ok(());
    }
    let Some(fields) = op.as_object_mut() else {
        return Ok(());
    };
    let keys: Vec<_> = SHORTHAND
        .iter()
        .filter(|(key, _)| fields.contains_key(*key))
        .collect();
    let named = fields.contains_key("solver") || fields.contains_key("input");
    match keys.as_slice() {
        [] => {}
        [(key, solver)] if !named => {
            let input = fields.remove(*key).unwrap_or_default();
            fields.insert("solver".into(), json!(solver));
            fields.insert("input".into(), input);
        }
        _ => return Err("Verify one solver at a time. Send solver and input once.".into()),
    }
    if let Some(name) = fields.get("solver").and_then(Value::as_str) {
        let name = name.strip_prefix("prospect_").unwrap_or(name).to_owned();
        fields.insert("solver".into(), json!(name));
    }
    Ok(())
}

fn decode<T: DeserializeOwned>(solver: &str, input: &Value) -> Result<T> {
    serde_json::from_value(input.clone())
        .map_err(|e| format!("Invalid {solver} input: {e}.").into())
}

fn digest(value: &Value) -> String {
    // serde_json's ordered map makes object key order immaterial.
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}

pub(super) fn solve(solver: Option<&str>, input: Option<&Value>) -> Result<Verified> {
    let (Some(solver), Some(input)) = (solver, input) else {
        return Err(format!(
            "Verify needs solver and input. Choose a solver from {}.",
            SOLVERS.join(", ")
        )
        .into());
    };
    let outcome = match solver {
        "options" => options(&decode(solver, input)?)?,
        "models" => models(&decode(solver, input)?)?,
        "schedule" => schedule(input)?,
        "dsm" => tearing(&decode(solver, input)?)?,
        "dynamics" => trajectories(&decode(solver, input)?)?,
        "outranking" => ranking(&decode(solver, input)?)?,
        "tail_bounds" => tails(&decode(solver, input)?)?,
        "lines" => lines(input)?,
        _ => {
            return Err(format!(
                "Unknown solver '{solver}'. Choose one of {}.",
                SOLVERS.join(", ")
            )
            .into());
        }
    };
    Ok(Verified {
        solver: solver.into(),
        request: input.clone(),
        input_sha256: digest(input),
        output_sha256: digest(&outcome.output),
        outcome,
        fact_id: None,
        finding_changed: false,
    })
}

fn options(req: &menu::MenuTableInput) -> Result<Outcome> {
    let out = menu::analyze_table(req)?;
    let report = &out.analysis.report;
    let best = match &report.outcome {
        menu::MenuOutcome::Exact { best } => best.as_ref(),
        _ => None,
    };
    Ok(Outcome {
        verdict: if best.is_some() {
            Verdict::Passed
        } else {
            Verdict::Failed
        },
        summary: report.summary.clone(),
        finding: json!({
            "winner": best.map(|p| &p.options),
            "target": report.target,
            "objective": best.map(|p| p.at),
        }),
        certificate: json!({
            "examined": out.analysis.funnel.examined,
            "feasible": out.analysis.funnel.feasible,
            "optimal_ties": out.analysis.optimal_ties.as_ref().map(|t| t.count),
            "runner_up_gap": out.analysis.runner_up.as_ref().map(|r| r.gap),
            "dual": out.dual_certificate.as_ref().map(|d| &d.summary),
        }),
        output: serde_json::to_value(&out)?,
    })
}

fn models(req: &models_disc::ModelDiscriminationRequest) -> Result<Outcome> {
    let out = models_disc::discriminate_models(req)?;
    let verdict = if out.surviving_models.is_empty() {
        Verdict::Failed
    } else if out.surviving_models.len() == 1
        || (out.stopping_rule.settled && out.surviving_actions.len() == 1)
    {
        Verdict::Passed
    } else {
        Verdict::Conditional
    };
    Ok(Outcome {
        verdict,
        summary: format!(
            "Surviving models: {}. Falsified: {}. {}",
            list(&out.surviving_models),
            list(&out.falsified_models),
            out.stopping_rule.reason
        ),
        finding: json!({"surviving": out.surviving_models, "falsified": out.falsified_models}),
        certificate: json!({
            "stopping_rule": out.stopping_rule,
            "recommended_experiment": out.recommended_experiment,
            "active_conflicts": out.active_conflicts.len(),
        }),
        output: serde_json::to_value(&out)?,
    })
}

fn schedule(input: &Value) -> Result<Outcome> {
    let batch = match input {
        Value::Array(items) => items
            .first()
            .is_some_and(|item| item.get("links").is_some())
            .then_some(input),
        _ => input.get("candidates"),
    };
    if let Some(batch) = batch {
        let candidates: Vec<stnu::StnuCandidate> = decode("schedule", batch)?;
        let out = stnu::check_schedule_candidates(&candidates)?;
        let (good, bad): (Vec<_>, Vec<_>) =
            out.iter().partition(|(_, r)| r.dynamically_controllable);
        let names = |items: &[(&String, &stnu::StnuDcResult)]| {
            items.iter().map(|(id, _)| (*id).clone()).collect::<Vec<_>>()
        };
        let gates: serde_json::Map<_, _> = good
            .iter()
            .map(|(id, r)| ((*id).clone(), json!(wait_gates(r))))
            .collect();
        let gated: String = good
            .iter()
            .filter(|(_, r)| !r.wait_rules.is_empty())
            .map(|(id, r)| format!(" Required WAIT gates for {id}: {}", wait_gates(r).join("; ")))
            .collect();
        let (good, bad) = (names(&good), names(&bad));
        return Ok(Outcome {
            verdict: if good.is_empty() {
                Verdict::Failed
            } else {
                Verdict::Passed
            },
            summary: format!(
                "Dynamically controllable schedules: {}. Not controllable: {}.{gated}",
                list(&good),
                list(&bad)
            ),
            finding: json!({"controllable": good, "uncontrollable": bad, "wait_gates": gates}),
            certificate: out
                .iter()
                .map(|(id, r)| (id.clone(), schedule_certificate(r)))
                .collect(),
            output: json!({"candidates": out}),
        });
    }
    let links = match input {
        Value::Array(_) => Some(input),
        _ => input.get("links").or_else(|| input.get("temporal_links")),
    }
    .ok_or("The schedule solver needs links or candidates.")?;
    let links: Vec<stnu::TemporalLink> = decode("schedule", links)?;
    let out = stnu::check_dynamic_controllability(&links)?;
    let summary = if out.dynamically_controllable {
        let gates = wait_gates(&out);
        if gates.is_empty() {
            "The schedule is dynamically controllable with no WAIT gates.".into()
        } else {
            format!(
                "The schedule is dynamically controllable if these gates hold: {}",
                gates.join("; ")
            )
        }
    } else {
        format!(
            "The schedule is not dynamically controllable. {}",
            out.violation_reason.as_deref().unwrap_or_default()
        )
    };
    Ok(Outcome {
        verdict: if out.dynamically_controllable {
            Verdict::Passed
        } else {
            Verdict::Failed
        },
        summary,
        finding: json!({
            "controllable": out.dynamically_controllable,
            "wait_gates": wait_gates(&out),
        }),
        certificate: schedule_certificate(&out),
        output: serde_json::to_value(&out)?,
    })
}

/// Each gate names its event and the time it must wait.
fn wait_gates(r: &stnu::StnuDcResult) -> Vec<&str> {
    r.wait_rules.iter().map(|w| w.description.as_str()).collect()
}

fn schedule_certificate(r: &stnu::StnuDcResult) -> Value {
    json!({
        "wait_rules": r.wait_rules.len(),
        "wait_gates": wait_gates(r),
        "conflict": r.conflict_certificate.as_ref().map(|c| &c.summary),
        "deadline_slacks": r.deadline_slacks.iter()
            .map(|s| (s.link_id.clone(), json!(s.slack_interval)))
            .collect::<serde_json::Map<_, _>>(),
    })
}

fn tearing(req: &dsm::Dsm) -> Result<Outcome> {
    let out = req.analyze();
    let torn: Vec<_> = out
        .tear_sets
        .iter()
        .flat_map(|t| &t.torn_edges)
        .map(|e| format!("{} -> {}", e.from, e.to))
        .collect();
    let cyclic = out.cyclic_clusters().count();
    let weight: f64 = out.tear_sets.iter().map(|t| t.torn_weight).sum();
    Ok(Outcome {
        verdict: if cyclic == 0 {
            Verdict::Passed
        } else {
            Verdict::Conditional
        },
        summary: if cyclic == 0 {
            format!("The structure is acyclic. Order: {}.", list(&out.sequence))
        } else {
            format!(
                "{cyclic} cyclic cluster(s). Tearing {} (weight {weight}) gives the order {}.",
                list(&torn),
                list(&out.sequence)
            )
        },
        finding: json!({"cyclic_clusters": cyclic, "torn": torn}),
        certificate: out
            .tear_sets
            .iter()
            .map(|t| {
                json!({
                    "torn_weight": t.torn_weight,
                    "exact": t.exact,
                    "lower_bound": t.dual_certificate.as_ref().map(|d| d.lower_bound),
                    "tight": t.dual_certificate.as_ref().map(|d| d.tight),
                })
            })
            .collect(),
        output: serde_json::to_value(&out)?,
    })
}

fn trajectories(req: &dynamics::DynamicsRequest) -> Result<Outcome> {
    let out = dynamics::analyze_dynamics(req)?;
    let exploit = out.exploit_loop_certificate.as_ref();
    let dominance = out
        .dominance
        .as_ref()
        .filter(|d| d.degenerate_dominant_found);
    let mut summary = match (&out.optimal_trajectory, out.feasible) {
        (Some(best), true) => format!(
            "A trajectory survives {} steps. Best {} found: {}.",
            out.horizon, out.objective_resource, best.final_objective
        ),
        (_, true) => format!("A trajectory survives {} steps.", out.horizon),
        _ => format!(
            "No surviving trajectory was found over {} steps. {}",
            out.horizon,
            out.failure_diagnostics
                .first()
                .map(|f| f.reason.as_str())
                .unwrap_or_default()
        ),
    };
    for note in [exploit.map(|e| &e.summary), dominance.map(|d| &d.summary)]
        .into_iter()
        .flatten()
    {
        summary.push(' ');
        summary.push_str(note);
    }
    Ok(Outcome {
        verdict: if !out.feasible {
            Verdict::Failed
        } else if exploit.is_some() || dominance.is_some() {
            Verdict::Conditional
        } else {
            Verdict::Passed
        },
        summary,
        finding: json!({
            "feasible": out.feasible,
            "exploit_loop": exploit.is_some(),
            "dominant_action": dominance.and_then(|d| d.dominant_action.as_ref()),
        }),
        certificate: json!({
            "examined": out.surviving_trajectories_examined,
            "final_objective": out.optimal_trajectory.as_ref().map(|t| t.final_objective),
            "exploit_gain_per_step": exploit.map(|e| e.objective_gain_per_step),
        }),
        output: serde_json::to_value(&out)?,
    })
}

fn ranking(req: &outranking::OutrankingMatrixRequest) -> Result<Outcome> {
    let out = outranking::analyze_outranking_matrix(req)?;
    Ok(Outcome {
        verdict: match out.pareto_kernel.len() {
            0 => Verdict::Failed,
            1 => Verdict::Passed,
            _ => Verdict::Conditional,
        },
        summary: format!(
            "Alternatives not outranked: {}. Strictly outranked: {}.{}",
            list(&out.pareto_kernel),
            list(&out.strictly_outranked),
            out.consensus_kernel
                .as_ref()
                .map(|k| format!(" Shared by every stakeholder: {}.", list(k)))
                .unwrap_or_default()
        ),
        finding: json!({
            "kernel": out.pareto_kernel,
            "outranked": out.strictly_outranked,
            "consensus": out.consensus_kernel,
        }),
        certificate: json!({
            "vetoes": out.veto_triggers,
            "incomparable_pairs": out.incomparable_kernel_pairs.len(),
        }),
        output: serde_json::to_value(&out)?,
    })
}

fn tails(req: &tail_bounds::TailBoundRequest) -> Result<Outcome> {
    use tail_bounds::TailSlaVerdict as Sla;
    let out = tail_bounds::analyze_tail_bounds(req)?;
    let named: Vec<_> = if out.candidate_reports.is_empty() {
        vec![("result", &out)]
    } else {
        out.candidate_reports
            .iter()
            .map(|(id, r)| (id.as_str(), r))
            .collect()
    };
    let verdict = if named.iter().any(|(_, r)| r.verdict == Some(Sla::GuaranteedMet)) {
        Verdict::Passed
    } else if named
        .iter()
        .all(|(_, r)| r.verdict == Some(Sla::GuaranteedViolated))
    {
        Verdict::Failed
    } else {
        Verdict::Conditional
    };
    let bounds: serde_json::Map<_, _> = named
        .iter()
        .map(|(id, r)| {
            (
                (*id).to_owned(),
                json!([r.guaranteed_lower_bound, r.guaranteed_upper_bound]),
            )
        })
        .collect();
    Ok(Outcome {
        verdict,
        summary: named
            .iter()
            .map(|(id, r)| {
                if out.candidate_reports.is_empty() {
                    r.explanation.clone()
                } else {
                    format!("{id}: {}", r.explanation)
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
        finding: named
            .iter()
            .map(|(id, r)| ((*id).to_owned(), json!(r.verdict)))
            .collect(),
        certificate: json!({
            "target_quantile": out.target_quantile,
            "bounds": bounds,
            "events": out.event_bounds,
        }),
        output: serde_json::to_value(&out)?,
    })
}

fn lines(input: &Value) -> Result<Outcome> {
    let text = input
        .as_str()
        .or_else(|| input["lines"].as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("The lines solver needs comparisons such as 'margin: 90 * 2 >= 100'.")?;
    let output = super::dispatch(json!({"action":"compare","lines":text}))?;
    let results = output["results"].as_array().cloned().unwrap_or_default();
    if results.is_empty() {
        return Err("The lines solver found no comparison to check.".into());
    }
    let verdict = if results.iter().any(|r| r["status"] == "failed") {
        Verdict::Failed
    } else if results.iter().all(|r| r["status"] == "met") {
        Verdict::Passed
    } else {
        Verdict::Conditional
    };
    let finding: Vec<_> = results
        .iter()
        .map(|r| json!({"line": r["line"], "status": r["status"]}))
        .collect();
    Ok(Outcome {
        verdict,
        summary: results
            .iter()
            .map(|r| {
                let name = r["label"].as_str().or(r["line"].as_str()).unwrap_or("line");
                format!("{name} is {}.", r["status"].as_str().unwrap_or("unchecked"))
            })
            .collect::<Vec<_>>()
            .join(" "),
        certificate: json!({"checked": results.len()}),
        finding: json!(finding),
        output,
    })
}

/// One stable record per decision and solver. Verifying again revises it.
fn default_id(decision: &str, solver: &str) -> String {
    let id = format!("verify.{decision}.{solver}");
    if id.len() <= 96 {
        return id;
    }
    let hash = format!("{:x}", Sha256::digest(decision.as_bytes()));
    format!("verify.{}.{solver}", &hash[..32])
}

impl Verified {
    pub(super) fn fact_id(&self) -> Option<&str> {
        self.fact_id.as_deref()
    }

    /// Evidence for `decision`. Everything the owner or host wrote stays put
    /// unless the verdict contradicts it.
    pub(super) fn patch(
        &mut self,
        history: &History,
        decision: &Decision,
        evidence_id: Option<&str>,
        gates_advice: bool,
    ) -> Result<Patch> {
        let id = evidence_id
            .map(str::to_owned)
            .unwrap_or_else(|| default_id(&decision.id, &self.solver));
        let source = format!("{SOURCE_PREFIX}{}", self.solver);
        if let Some(old) = history.evidence.get(&id).and_then(|v| v.last())
            && (old.source != source || !decision.sources.contains(&id))
        {
            return Err(format!(
                "Evidence ID '{id}' already holds other evidence. Choose another evidence_id."
            )
            .into());
        }
        let prior = history.fact(&id);
        let finding = &self.outcome.finding;
        let verdict = self.outcome.verdict;
        self.finding_changed = prior.is_some_and(|f| {
            serde_json::from_str::<Value>(&f.quote).map_or(true, |old| {
                old["finding"] != *finding || old["verdict"] != verdict.as_str()
            })
        });
        let contradicts = verdict == Verdict::Failed
            || (self.finding_changed && decision.status != Status::Open);
        let mut record = json!({
            "solver": self.solver,
            "verdict": verdict,
            "finding": finding,
            "certificate": self.outcome.certificate,
            "input_sha256": self.input_sha256,
            "output_sha256": self.output_sha256,
        });
        if self.request.to_string().len() <= MAX_REQUEST_BYTES {
            record["request"] = self.request.clone();
        }
        let fact = Fact {
            text: format!(
                "{} {}. {}",
                self.solver,
                verdict.as_str(),
                self.summary()
            ),
            kind: Kind::Derived,
            quote: record.to_string(),
            source,
            scope: "Exact for the supplied model. It does not establish that the inputs are true or complete.".into(),
            // Evidence that once bore on the advice never stops doing so.
            auxiliary: !contradicts && !gates_advice && prior.is_none_or(|f| f.auxiliary),
            id: id.clone(),
            ..Default::default()
        };
        self.fact_id = Some(id);
        let mut patch = Patch {
            facts: vec![fact],
            ..Default::default()
        };
        if !contradicts && !decision.stale {
            keep_advice(&mut patch, decision);
        }
        Ok(patch)
    }

    fn summary(&self) -> String {
        let text = self.outcome.summary.trim();
        if text.chars().count() <= MAX_SUMMARY_CHARS {
            return text.to_owned();
        }
        let mut short: String = text.chars().take(MAX_SUMMARY_CHARS).collect();
        short.push('…');
        short
    }

    /// A replay recomputes the output. Only name a record this input produced.
    pub(super) fn recall(&mut self, history: &History, decision: &str, evidence_id: Option<&str>) {
        let id = evidence_id
            .map(str::to_owned)
            .unwrap_or_else(|| default_id(decision, &self.solver));
        if history
            .fact(&id)
            .is_some_and(|f| f.quote.contains(&self.input_sha256))
        {
            self.fact_id = Some(id);
        }
    }

    pub(super) fn attach(self, reply: &mut Value) {
        reply["verification"] = json!({
            "solver": self.solver,
            "verdict": self.outcome.verdict,
            "fact_id": self.fact_id,
            "summary": self.summary(),
            "finding": self.outcome.finding,
            "finding_changed": self.finding_changed,
            "input_sha256": self.input_sha256,
            "output_sha256": self.output_sha256,
        });
        reply["solver_result"] = self.outcome.output;
    }
}

/// Revising a load-bearing record clears the advice by default. Restate the
/// current advice when the new result does not contradict it.
fn keep_advice(patch: &mut Patch, d: &Decision) {
    let text = |s: &String| (!s.trim().is_empty()).then(|| s.clone());
    patch.recommendation = text(&d.recommendation);
    patch.rationale = text(&d.rationale);
    patch.next_test = text(&d.next_test);
    patch.reasoning = (d.reasoning != Default::default()).then(|| d.reasoning.clone());
    patch.contingencies = (!d.contingencies.is_empty()).then(|| d.contingencies.clone());
    patch.menu.clone_from(&d.menu);
    patch.joint.clone_from(&d.joint);
}
