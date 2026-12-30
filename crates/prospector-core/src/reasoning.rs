//! Choose a next action from a host's proposals. The host owns the decision
//! history. Only a complete, explicitly supplied loss table enables arithmetic.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    #[default]
    Advise,
    Investigate,
    Challenge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Recommend,
    Explore,
    Inspect,
    Calculate,
    Experiment,
    Ask,
    Challenge,
}

impl ActionKind {
    fn is_check(self) -> bool {
        matches!(self, Self::Inspect | Self::Calculate | Self::Experiment)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerStatus {
    #[default]
    Open,
    Settled,
    Factual,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerChoice {
    pub id: String,
    pub question: String,
    pub status: OwnerStatus,
    pub consequential: bool,
}

impl OwnerChoice {
    fn needs_answer(&self) -> bool {
        self.status == OwnerStatus::Open && self.consequential
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consequence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub id: String,
    pub kind: ActionKind,
    pub text: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<Outcome>,
}

impl Candidate {
    fn incomplete(&self) -> bool {
        self.outcomes.len() < 2 || self.outcomes.iter().any(|o| o.consequence.is_none())
    }

    fn changes_choice(&self) -> bool {
        let mut known = self
            .outcomes
            .iter()
            .filter_map(|o| o.consequence.as_deref());
        known
            .next()
            .is_some_and(|a| known.any(|b| b.trim() != a.trim()))
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReasoningInput {
    pub candidates: Vec<Candidate>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub explanations: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub counterexamples: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<DecisionTable>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Selection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Candidate>,
    /// Independent evidence work can proceed while the owner considers an
    /// open policy. A suggestion here never authorizes an experiment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub immediate: Option<Candidate>,
    pub reason: String,
    /// True only when no further probe is warranted under the supplied model.
    pub stop: bool,
    pub open_owners: Vec<String>,
    pub unknown_consequences: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assessment: Option<TableAssessment>,
}

/// All vectors use the exact order of `states`. A test gives one deterministic
/// observation per state. Costs and losses must share a unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionTable {
    pub states: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probabilities: Option<Vec<f64>>,
    pub actions: Vec<DecisionAction>,
    pub tests: Vec<DecisionTest>,
    #[serde(default = "two_steps")]
    pub depth: u8,
}

fn two_steps() -> u8 {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAction {
    pub id: String,
    pub losses: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionTest {
    pub id: String,
    pub cost: f64,
    pub outcomes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    ExpectedLoss,
    WorstCaseRegret,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableAssessment {
    pub metric: Metric,
    pub dominated: Vec<String>,
    pub stop_action: String,
    pub stop_value: f64,
    pub tests: Vec<TestScore>,
    pub policy: Policy,
    pub reduction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestScore {
    pub id: String,
    /// Cost of this test and then acting immediately.
    pub one_step: f64,
    /// Cost including optimal conditional follow-ups within the chosen depth.
    pub value: f64,
    pub reduction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub next: String,
    /// Conditional cost from this point, excluding already paid tests.
    pub value: f64,
    /// An empty map ends the policy at a terminal action.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outcomes: BTreeMap<String, Policy>,
}

const MAX_ITEMS: usize = 64;
const MAX_ACTIONS: usize = 32;
const MAX_TESTS: usize = 16;

fn text(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 2048 {
        return Err(format!("{field} must contain text of at most 2048 bytes"));
    }
    Ok(())
}

fn key(value: &str, field: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(format!(
            "{field} must be a nonempty, trimmed key of at most 128 bytes"
        ));
    }
    Ok(())
}

fn unique<'a>(values: impl Iterator<Item = &'a str>, field: &str) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for value in values {
        key(value, field)?;
        if !seen.insert(value) {
            return Err(format!("duplicate {field} '{value}'"));
        }
    }
    Ok(())
}

fn validate_input(input: &ReasoningInput, owners: &[OwnerChoice]) -> Result<(), String> {
    if input.candidates.len() > MAX_ITEMS || owners.len() > MAX_ITEMS {
        return Err(format!(
            "at most {MAX_ITEMS} candidates and owner choices are supported"
        ));
    }
    for entries in [
        &input.explanations,
        &input.alternatives,
        &input.counterexamples,
    ] {
        if entries.len() > MAX_ITEMS {
            return Err(format!(
                "each context list supports at most {MAX_ITEMS} entries"
            ));
        }
        for entry in entries {
            text(entry, "context entry")?;
        }
    }
    unique(owners.iter().map(|o| o.id.as_str()), "owner id")?;
    for owner in owners {
        text(&owner.question, "owner question")?;
    }
    unique(
        input.candidates.iter().map(|c| c.id.as_str()),
        "candidate id",
    )?;
    for c in &input.candidates {
        text(&c.text, "candidate text")?;
        text(&c.reason, "candidate reason")?;
        if let Some(id) = &c.owner {
            if !owners.iter().any(|o| o.id == *id) {
                return Err(format!(
                    "candidate '{}' references an unknown owner choice",
                    c.id
                ));
            }
        } else if c.kind == ActionKind::Ask {
            return Err(format!("ask '{}' requires an owner choice", c.id));
        }
        if c.outcomes.len() > MAX_ITEMS {
            return Err(format!("candidate '{}' has too many outcomes", c.id));
        }
        unique(c.outcomes.iter().map(|o| o.label.as_str()), "outcome label")?;
        for outcome in &c.outcomes {
            if let Some(effect) = &outcome.consequence {
                text(effect, "consequence")?;
            }
        }
    }
    Ok(())
}

fn validate_table(table: &DecisionTable) -> Result<(), String> {
    let n = table.states.len();
    if !(1..=MAX_ITEMS).contains(&n)
        || !(1..=MAX_ACTIONS).contains(&table.actions.len())
        || table.tests.len() > MAX_TESTS
        || !(1..=2).contains(&table.depth)
    {
        return Err(format!(
            "expected 1..={MAX_ITEMS} states, 1..={MAX_ACTIONS} actions, at most {MAX_TESTS} tests and depth 1 or 2"
        ));
    }
    unique(table.states.iter().map(String::as_str), "state")?;
    unique(
        table
            .actions
            .iter()
            .map(|a| a.id.as_str())
            .chain(table.tests.iter().map(|t| t.id.as_str())),
        "action or test id",
    )?;
    if let Some(p) = &table.probabilities
        && (p.len() != n
            || p.iter().any(|x| !(0.0..=1.0).contains(x))
            || (p.iter().sum::<f64>() - 1.0).abs() > 1e-9)
    {
        return Err("supply one probability per state summing to 1, or omit probabilities".into());
    }
    for a in &table.actions {
        if a.losses.len() != n || a.losses.iter().any(|x| !x.is_finite() || *x < 0.0) {
            return Err(format!(
                "'{}' requires one finite nonnegative loss per state",
                a.id
            ));
        }
    }
    for t in &table.tests {
        if !t.cost.is_finite() || t.cost < 0.0 || t.outcomes.len() != n {
            return Err(format!(
                "'{}' requires a finite nonnegative cost and one result per state",
                t.id
            ));
        }
        for label in &t.outcomes {
            key(label, "test outcome")?;
        }
    }
    Ok(())
}

fn validate_bindings(table: &DecisionTable, candidates: &[Candidate]) -> Result<(), String> {
    for a in &table.actions {
        if !candidates
            .iter()
            .any(|c| c.id == a.id && c.kind == ActionKind::Recommend)
        {
            return Err(format!(
                "table action '{}' needs a matching recommendation",
                a.id
            ));
        }
    }
    for t in &table.tests {
        let Some(c) = candidates
            .iter()
            .find(|c| c.id == t.id && c.kind.is_check())
        else {
            return Err(format!("table test '{}' needs a matching check", t.id));
        };
        if !c.outcomes.is_empty()
            && c.outcomes.iter().map(|o| &o.label).collect::<BTreeSet<_>>()
                != t.outcomes.iter().collect::<BTreeSet<_>>()
        {
            return Err(format!(
                "test '{}' and candidate outcome labels disagree",
                t.id
            ));
        }
    }
    for c in candidates {
        if (c.kind == ActionKind::Recommend && !table.actions.iter().any(|a| a.id == c.id))
            || (c.kind.is_check() && !table.tests.iter().any(|t| t.id == c.id))
        {
            return Err(format!(
                "candidate '{}' is missing from the decision table",
                c.id
            ));
        }
    }
    Ok(())
}

// Treat differences at round-off scale as ties. In particular, a free
// observation must not win merely by changing the summation order.
fn improves(value: f64, baseline: f64) -> bool {
    baseline - value > 64.0 * f64::EPSILON * baseline
}

fn finite(value: f64) -> Result<f64, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("decision cost overflowed, rescale all losses and costs together".into())
    }
}

struct Model<'a> {
    table: &'a DecisionTable,
    actions: Vec<&'a DecisionAction>,
    oracle: Vec<f64>,
}

impl Model<'_> {
    fn mass(&self, states: &[usize]) -> f64 {
        self.table
            .probabilities
            .as_ref()
            .map_or(1.0, |p| states.iter().map(|&i| p[i]).sum())
    }

    fn terminal(&self, states: &[usize]) -> Result<Policy, String> {
        let mass = self.mass(states);
        let mut best = Policy {
            next: String::new(),
            value: f64::INFINITY,
            outcomes: BTreeMap::new(),
        };
        for action in &self.actions {
            let value = if let Some(p) = &self.table.probabilities {
                finite(states.iter().map(|&i| p[i] / mass * action.losses[i]).sum())?
            } else {
                states
                    .iter()
                    .map(|&i| action.losses[i] - self.oracle[i])
                    .fold(0.0, f64::max)
            };
            if value < best.value {
                best.value = value;
                best.next.clone_from(&action.id);
            }
        }
        Ok(best)
    }

    /// Return the cost of acting now and the best policy on this subset.
    /// Only the root needs a comparison row for every available test.
    fn solve(
        &self,
        states: &[usize],
        depth: u8,
        mut scores: Option<&mut Vec<TestScore>>,
    ) -> Result<(f64, Policy), String> {
        let mut best = self.terminal(states)?;
        let now = best.value;
        if depth == 0 || (states.len() == 1 && scores.is_none()) {
            return Ok((now, best));
        }
        let mass = self.mass(states);
        let mut best_one_step = now;
        for test in &self.table.tests {
            let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for &i in states {
                groups.entry(&test.outcomes[i]).or_default().push(i);
            }
            // A repeated deterministic test cannot split its own result.
            if groups.len() == 1 && scores.is_none() {
                continue;
            }
            let mut outcomes = BTreeMap::new();
            let mut one_step = 0.0_f64;
            let mut future = 0.0_f64;
            for (label, group) in groups {
                let (immediate, child) = self.solve(&group, depth - 1, None)?;
                if self.table.probabilities.is_some() {
                    let weight = self.mass(&group) / mass;
                    one_step += weight * immediate;
                    future += weight * child.value;
                } else {
                    one_step = one_step.max(immediate);
                    future = future.max(child.value);
                }
                outcomes.insert(label.to_owned(), child);
            }
            let one_step = finite(test.cost + one_step)?;
            let value = finite(test.cost + future)?;
            if let Some(rows) = &mut scores {
                rows.push(TestScore {
                    id: test.id.clone(),
                    one_step,
                    value,
                    reduction: now - value,
                });
            }
            // Stop wins a tie. Between equally useful policies prefer the one
            // that still does better if we cannot run the conditional check.
            if outcomes.len() > 1
                && improves(value, now)
                && (improves(value, best.value)
                    || (!improves(best.value, value) && improves(one_step, best_one_step)))
            {
                best = Policy {
                    next: test.id.clone(),
                    value,
                    outcomes,
                };
                best_one_step = one_step;
            }
        }
        Ok((now, best))
    }
}

/// Evaluate a complete table independently of any natural-language proposal.
/// Without probabilities the objective is worst-case avoidable loss plus
/// incurred check costs. No prior is inferred.
pub fn assess_table(table: &DecisionTable) -> Result<TableAssessment, String> {
    validate_table(table)?;
    let mut dominated = Vec::new();
    let mut actions = Vec::new();
    for action in &table.actions {
        let beaten = table.actions.iter().any(|other| {
            other.losses != action.losses
                && other.losses.iter().zip(&action.losses).all(|(a, b)| a <= b)
        });
        if beaten {
            dominated.push(action.id.clone());
        } else {
            actions.push(action);
        }
    }
    let oracle = (0..table.states.len())
        .map(|i| {
            actions
                .iter()
                .map(|a| a.losses[i])
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let model = Model {
        table,
        actions,
        oracle,
    };
    // A zero-mass state is never conditioned on. It remains part of the
    // explicit statewise dominance check above.
    let states: Vec<_> = (0..table.states.len())
        .filter(|&i| table.probabilities.as_ref().is_none_or(|p| p[i] > 0.0))
        .collect();
    let mut tests = Vec::new();
    let stop = model.terminal(&states)?;
    let (_, policy) = model.solve(&states, table.depth, Some(&mut tests))?;
    Ok(TableAssessment {
        metric: if table.probabilities.is_some() {
            Metric::ExpectedLoss
        } else {
            Metric::WorstCaseRegret
        },
        dominated,
        stop_action: stop.next,
        stop_value: stop.value,
        tests,
        reduction: stop.value - policy.value,
        policy,
    })
}

/// Prefer concrete, decision-changing observations. In the absence of costs
/// this is a qualitative routing convention, never an estimate of savings.
fn check(input: &ReasoningInput, changing: bool) -> Option<&Candidate> {
    [
        ActionKind::Inspect,
        ActionKind::Calculate,
        ActionKind::Experiment,
    ]
    .into_iter()
    .find_map(|kind| {
        input.candidates.iter().find(|c| {
            c.kind == kind
                && if changing {
                    c.changes_choice()
                } else {
                    c.incomplete()
                }
        })
    })
}

fn independent_step(
    input: &ReasoningInput,
    assessment: Option<&TableAssessment>,
) -> Option<Candidate> {
    // In a loss model, follow only the selected policy. In a qualitative
    // model, require a demonstrated difference between possible outcomes.
    for kind in [ActionKind::Inspect, ActionKind::Calculate] {
        if let Some(c) = input.candidates.iter().find(|c| {
            c.kind == kind
                && c.owner.is_none()
                && assessment.map_or_else(|| c.changes_choice(), |a| a.policy.next == c.id)
        }) {
            return Some(c.clone());
        }
    }
    None
}

fn owner_question(input: &ReasoningInput, owner: &OwnerChoice) -> Candidate {
    let linked = input
        .candidates
        .iter()
        .filter(|c| c.kind == ActionKind::Ask && c.owner.as_ref() == Some(&owner.id))
        .min_by_key(|c| (!c.changes_choice(), c.incomplete()));
    if let Some(c) = linked {
        // An assistant can propose consequences, but cannot rewrite the
        // host's question or declare its policy settled.
        return Candidate {
            text: owner.question.clone(),
            ..c.clone()
        };
    }
    let mut id = owner.id.clone();
    let mut suffix = 0;
    while input.candidates.iter().any(|c| c.id == id) {
        suffix += 1;
        id = format!("owner-question-{suffix}");
    }
    Candidate {
        id,
        kind: ActionKind::Ask,
        text: owner.question.clone(),
        reason: "The owner has an open choice that changes the commitment.".into(),
        owner: Some(owner.id.clone()),
        outcomes: Vec::new(),
    }
}

fn table_reason(assessment: &TableAssessment) -> String {
    let metric = match assessment.metric {
        Metric::ExpectedLoss => "expected loss",
        Metric::WorstCaseRegret => "worst-case regret",
    };
    if assessment.policy.outcomes.is_empty() {
        format!(
            "Act now. No available check lowers {metric} below {} within this horizon.",
            assessment.stop_value
        )
    } else {
        format!(
            "Including check costs, {metric} falls from {} to {}.",
            assessment.stop_value, assessment.policy.value
        )
    }
}

/// Select a single action while retaining every unresolved, consequential
/// owner choice. Proposals are inert. This function performs no tool calls.
pub fn select_action(input: &ReasoningInput, owners: &[OwnerChoice]) -> Result<Selection, String> {
    select_action_for(input, owners, Intent::Advise)
}

pub fn select_action_for(
    input: &ReasoningInput,
    owners: &[OwnerChoice],
    intent: Intent,
) -> Result<Selection, String> {
    validate_input(input, owners)?;
    let assessment = if let Some(table) = &input.table {
        let assessed = assess_table(table)?;
        validate_bindings(table, &input.candidates)?;
        Some(assessed)
    } else {
        None
    };
    let mut result = Selection {
        open_owners: owners
            .iter()
            .filter(|o| o.needs_answer())
            .map(|o| o.id.clone())
            .collect(),
        assessment,
        ..Selection::default()
    };
    // A table covers its tests even if the optional prose labels are absent.
    for c in &input.candidates {
        let live_ask = c.kind == ActionKind::Ask
            && c.owner
                .as_ref()
                .is_some_and(|id| result.open_owners.contains(id));
        if (live_ask && !c.changes_choice())
            || (c.incomplete() && (live_ask || (c.kind.is_check() && input.table.is_none())))
        {
            result.unknown_consequences.push(c.id.clone());
        }
    }
    // A shared reversible step never authorizes a final promise. Even a
    // unanimous table can only describe the scope its author modeled.
    if let Some(owner) = owners.iter().find(|o| o.needs_answer()) {
        result.immediate = independent_step(input, result.assessment.as_ref());
        let question = owner_question(input, owner);
        if question.outcomes.is_empty() && !result.unknown_consequences.contains(&question.id) {
            result.unknown_consequences.push(question.id.clone());
        }
        result.reason = if question.changes_choice() {
            question.reason.clone()
        } else {
            "The owner choice is open. Its final consequences are still unknown.".into()
        };
        result.action = Some(question);
        return Ok(result);
    }

    let find = |kind| input.candidates.iter().find(|c| c.kind == kind);
    if intent == Intent::Challenge
        && let Some(c) = find(ActionKind::Challenge)
    {
        result.action = Some(c.clone());
        result.reason = c.reason.clone();
        return Ok(result);
    }
    if let Some(assessment) = &result.assessment {
        result.action = input
            .candidates
            .iter()
            .find(|c| c.id == assessment.policy.next)
            .cloned();
        result.stop = assessment.policy.outcomes.is_empty();
        result.reason = table_reason(assessment);
        return Ok(result);
    }

    let mut recommendations = input
        .candidates
        .iter()
        .filter(|c| c.kind == ActionKind::Recommend);
    let first = recommendations.next();
    let competing = recommendations.next().is_some();
    let chosen = check(input, true)
        .or_else(|| {
            if intent == Intent::Investigate {
                check(input, false)
            } else {
                None
            }
        })
        .or(first.filter(|_| !competing))
        .or_else(|| find(ActionKind::Explore))
        .or_else(|| find(ActionKind::Challenge))
        .or_else(|| check(input, false));
    if let Some(c) = chosen {
        result.action = Some(c.clone());
        result.reason = c.reason.clone();
        result.stop = c.kind == ActionKind::Recommend && result.unknown_consequences.is_empty();
        if !result.unknown_consequences.is_empty() {
            result
                .reason
                .push_str(" Some proposed checks have unknown consequences.");
        }
    } else if competing {
        result.reason =
            "Several recommendations remain. No basis for choosing between them was supplied."
                .into();
    } else if input.candidates.is_empty() {
        result.reason = "No candidate action was supplied. Its usefulness is unknown.".into();
    } else {
        result.stop = true;
        result.reason = "No consequential owner choice remains and no proposed check changes the stated commitment.".into();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, kind: ActionKind) -> Candidate {
        Candidate {
            id: id.into(),
            kind,
            text: format!("Proposed {id}"),
            reason: format!("Reason for {id}"),
            owner: None,
            outcomes: Vec::new(),
        }
    }

    fn outcome(label: &str, consequence: Option<&str>) -> Outcome {
        Outcome {
            label: label.into(),
            consequence: consequence.map(String::from),
        }
    }

    fn owner(status: OwnerStatus) -> OwnerChoice {
        OwnerChoice {
            id: "publishing".into(),
            question: "Who chooses the visible ending?".into(),
            status,
            consequential: true,
        }
    }

    fn question() -> Candidate {
        Candidate {
            owner: Some("publishing".into()),
            outcomes: vec![
                outcome(
                    "writer",
                    Some("Publish one ending and retain the other in history"),
                ),
                outcome("editor", Some("Block publication until selection")),
            ],
            ..candidate("ask-policy", ActionKind::Ask)
        }
    }

    #[test]
    fn open_policy_allows_only_independent_informative_inspection() {
        let mut step = candidate("verify", ActionKind::Inspect);
        step.outcomes = vec![
            outcome("pass", Some("Proceed")),
            outcome("fail", Some("Revise")),
        ];
        let mut input = ReasoningInput {
            candidates: vec![step.clone(), question()],
            ..Default::default()
        };
        let owners = [owner(OwnerStatus::Open)];
        let choice = select_action(&input, &owners).unwrap();
        assert_eq!(choice.action.unwrap().kind, ActionKind::Ask);
        assert_eq!(choice.immediate, Some(step));
        assert!(!choice.stop);
        input.candidates[0].owner = Some(owners[0].id.clone());
        assert!(select_action(&input, &owners).unwrap().immediate.is_none());
        input.candidates[0].owner = None;
        input.candidates[0].kind = ActionKind::Experiment;
        assert!(select_action(&input, &owners).unwrap().immediate.is_none());
        input.candidates[0].kind = ActionKind::Calculate;
        input.candidates[0].outcomes[1].consequence = Some("Proceed".into());
        assert!(select_action(&input, &owners).unwrap().immediate.is_none());
    }

    #[test]
    fn ordinary_advice_builds_fresh_candidates_without_overwriting_host_proposals() {
        use crate::decisions::Decision;
        let mut d = Decision {
            recommendation: "Keep both drafts".into(),
            next_test: "Check the publication agreement".into(),
            ..Default::default()
        };
        d.reasoning
            .counterexamples
            .push("A merge could hide one ending.".into());
        d.select().unwrap();
        assert_eq!(
            d.selection.action.as_ref().unwrap().kind,
            ActionKind::Recommend
        );
        assert_eq!(d.selection.unknown_consequences, ["next-check"]);
        assert!(!d.selection.stop);
        d.intent = Intent::Investigate;
        d.select().unwrap();
        assert_eq!(
            d.selection.action.as_ref().unwrap().kind,
            ActionKind::Inspect
        );
        d.intent = Intent::Challenge;
        d.select().unwrap();
        assert_eq!(
            d.selection.action.as_ref().unwrap().kind,
            ActionKind::Challenge
        );
        assert!(d.reasoning.candidates.is_empty());
        d.stale = true;
        d.select().unwrap();
        assert!(d.selection.action.is_none());
        d.stale = false;
        d.reasoning
            .candidates
            .push(candidate("custom", ActionKind::Explore));
        d.select().unwrap();
        assert_eq!(d.selection.action.unwrap().id, "custom");
    }

    #[test]
    fn inferred_consequences_hold_the_remaining_checks_fixed() {
        use crate::calculation::{Evaluation, Status::*};
        use crate::decisions::{Checked, Contingency, Decision};
        let result = |id: &str, status| Checked {
            id: id.into(),
            label: id.into(),
            inputs: Default::default(),
            evaluation: Evaluation {
                status,
                summary: String::new(),
                detail: Default::default(),
                coverage: Default::default(),
                assumptions: vec![],
                limitations: vec![],
            },
        };
        let branch = |a, b, action: &str| Contingency {
            when: [("storage".into(), a), ("time".into(), b)].into(),
            recommendation: action.into(),
            next_test: "Inspect inputs".into(),
        };
        let mut d = Decision {
            results: vec![result("storage", Unresolved), result("time", Met)],
            contingencies: vec![
                branch(Met, Met, "Keep raw"),
                branch(Failed, Failed, "Discard"),
            ],
            recommendation: "Unsafe default".into(),
            ..Default::default()
        };
        d.select().unwrap();
        assert_eq!(d.selection.unknown_consequences, ["resolve-0"]);
        assert_eq!(
            d.selection.action.as_ref().unwrap().outcomes[1].consequence,
            None
        );
        d.contingencies.push(branch(Failed, Met, "Compress"));
        d.owners.push(owner(OwnerStatus::Open));
        d.select().unwrap();
        let step = d.selection.immediate.unwrap();
        assert_eq!(step.kind, ActionKind::Inspect);
        assert_eq!(step.outcomes[1].consequence.as_deref(), Some("Compress"));
        assert_eq!(d.selection.action.unwrap().kind, ActionKind::Ask);
    }

    #[test]
    fn common_first_step_cannot_close_a_policy_or_replace_the_owner_question() {
        let mut input = ReasoningInput {
            candidates: vec![candidate("save-both", ActionKind::Recommend), question()],
            ..ReasoningInput::default()
        };
        let mut owners = vec![owner(OwnerStatus::Open), owner(OwnerStatus::Open)];
        owners[1].id = "attribution".into();
        let selection = select_action(&input, &owners).unwrap();
        assert_eq!(selection.open_owners, ["publishing", "attribution"]);
        let ask = selection.action.unwrap();
        assert_eq!(ask.kind, ActionKind::Ask);
        assert_eq!(ask.text, owners[0].question);
        assert_eq!(ask.outcomes, question().outcomes);
        assert!(selection.unknown_consequences.is_empty());
        assert!(!selection.stop);

        // A shared first step doesn't model the final promise.
        for o in &mut input.candidates[1].outcomes {
            o.consequence = Some("save both".into());
        }
        let selected = select_action(&input, &owners).unwrap();
        assert_eq!(selected.action.unwrap().kind, ActionKind::Ask);
        assert_eq!(selected.unknown_consequences, ["ask-policy"]);

        input.candidates.pop();
        let selected = select_action(&input, &owners).unwrap();
        let ask = selected.action.unwrap();
        assert_eq!(ask.owner.as_deref(), Some("publishing"));
        assert_eq!(selected.unknown_consequences, [ask.id]);
    }

    #[test]
    fn settled_factual_and_inconsequential_choices_never_prompt_for_approval() {
        let input = ReasoningInput {
            candidates: vec![question(), candidate("save-both", ActionKind::Recommend)],
            ..ReasoningInput::default()
        };
        for choice in [
            owner(OwnerStatus::Settled),
            owner(OwnerStatus::Factual),
            OwnerChoice {
                consequential: false,
                ..owner(OwnerStatus::Open)
            },
        ] {
            let selected = select_action(&input, &[choice]).unwrap();
            assert_eq!(selected.action.unwrap().id, "save-both");
            assert!(selected.open_owners.is_empty() && selected.stop);
        }
    }

    #[test]
    fn distinguish_missing_mapping_from_an_irrelevant_measurement() {
        let mut input = ReasoningInput {
            candidates: vec![
                candidate("fallback", ActionKind::Recommend),
                candidate("bound", ActionKind::Inspect),
                candidate("failure", ActionKind::Challenge),
            ],
            ..ReasoningInput::default()
        };
        let probe = |input: &ReasoningInput, intent| select_action_for(input, &[], intent).unwrap();
        let selected = probe(&input, Intent::Advise);
        assert_eq!(selected.action.unwrap().id, "fallback");
        assert_eq!(selected.unknown_consequences, ["bound"]);
        assert!(!selected.stop);
        assert_eq!(
            probe(&input, Intent::Investigate).action.unwrap().id,
            "bound"
        );
        assert_eq!(
            probe(&input, Intent::Challenge).action.unwrap().id,
            "failure"
        );
        input.candidates[1].outcomes =
            vec![outcome("below", Some("fallback")), outcome("above", None)];
        assert_eq!(
            probe(&input, Intent::Advise).unknown_consequences,
            ["bound"]
        );
        input.candidates[1].outcomes[1].consequence = Some("fallback".into());
        let selected = probe(&input, Intent::Investigate);
        assert!(selected.stop && selected.unknown_consequences.is_empty());
        input.candidates[1].outcomes[0].consequence = Some("smaller allocation".into());
        let selected = probe(&input, Intent::Advise);
        assert_eq!(selected.action.unwrap().id, "bound");
        assert!(!selected.stop);
    }

    #[test]
    fn no_invented_preference_between_incomparable_recommendations() {
        let mut input = ReasoningInput::default();
        assert!(!select_action(&input, &[]).unwrap().stop);
        input.candidates = vec![
            candidate("keep", ActionKind::Recommend),
            candidate("rotate", ActionKind::Recommend),
        ];
        let selected = select_action(&input, &[]).unwrap();
        assert!(selected.action.is_none() && !selected.stop);
        input
            .candidates
            .push(candidate("compare", ActionKind::Explore));
        assert_eq!(
            select_action(&input, &[]).unwrap().action.unwrap().id,
            "compare"
        );
    }

    #[test]
    fn validate_proposals_and_reject_unlinked_questions() {
        let mut input = ReasoningInput {
            candidates: vec![question()],
            ..ReasoningInput::default()
        };
        let owners = [owner(OwnerStatus::Open)];
        assert!(select_action(&input, &[]).is_err());
        assert!(select_action(&input, &[owners[0].clone(), owners[0].clone()]).is_err());
        input.candidates[0].owner = None;
        assert!(select_action(&input, &owners).is_err());
        input.candidates = vec![question(), question()];
        assert!(select_action(&input, &owners).is_err());
        input.candidates.pop();
        input.candidates[0].outcomes.push(outcome("editor", None));
        assert!(select_action(&input, &owners).is_err());
        input.candidates.clear();
        input.explanations = vec!["a".repeat(2049)];
        assert!(select_action(&input, &owners).is_err());
        input.explanations = vec!["a".into(); MAX_ITEMS + 1];
        assert!(select_action(&input, &owners).is_err());
    }

    // Synthetic checks reproduced from the research package's decisions.py.
    // These are assumptions in hours, not measurements of a user's project.
    fn migration() -> DecisionTable {
        toml::from_str(
            r#"
            states = ["00", "01", "10", "11"]
            depth = 1
            probabilities = [0.475, 0.025, 0.475, 0.025]
            actions = [
                {id="fast-a", losses=[0,120,1,121]},
                {id="reader-a", losses=[4,4,5,5]},
                {id="fast-b", losses=[1,121,0,120]},
                {id="reader-b", losses=[5,5,4,4]}
            ]
            tests = [
                {id="layout", cost=0.25, outcomes=["a","a","b","b"]},
                {id="legacy", cost=0.5, outcomes=["no","yes","no","yes"]}
            ]
        "#,
        )
        .unwrap()
    }

    fn paired() -> DecisionTable {
        toml::from_str(
            r#"
            states = ["00", "01", "10", "11"]
            probabilities = [0.25, 0.25, 0.25, 0.25]
            actions = [
                {id="standard", losses=[6,6,6,6]},
                {id="fast", losses=[16,16,16,0]}
            ]
            tests = [
                {id="first", cost=0.5, outcomes=["fail","fail","pass","pass"]},
                {id="second", cost=0.5, outcomes=["fail","pass","fail","pass"]}
            ]
        "#,
        )
        .unwrap()
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-10, "{actual} != {expected}");
    }

    #[test]
    fn migration_values_include_cost_and_regret_subtracts_the_oracle() {
        let mut table = migration();
        let a = assess_table(&table).unwrap();
        assert_eq!(a.metric, Metric::ExpectedLoss);
        near(a.stop_value, 4.5);
        near(a.tests[0].value, 4.25);
        near(a.tests[1].value, 1.2);
        near(a.reduction, 3.3);
        assert_eq!(a.policy.next, "legacy");
        table.probabilities = None;
        let a = assess_table(&table).unwrap();
        assert_eq!(a.metric, Metric::WorstCaseRegret);
        near(a.stop_value, 5.0);
        near(a.tests[0].value, 4.25);
        near(a.tests[1].value, 1.5);
        assert_eq!(a.policy.next, "legacy");
    }

    #[test]
    fn compare_all_sixty_three_migration_cases_with_direct_costs() {
        let mut t = migration();
        for charge in [0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0] {
            t.tests[1].cost = charge;
            for q in [1, 5, 10, 20, 30, 50, 100, 250, 500] {
                let p = q as f64 / 1000.0;
                t.probabilities = Some([(1.0 - p) / 2.0, p / 2.0].repeat(2));
                let a = assess_table(&t).unwrap();
                let reader = (120.0 * p).min(4.0);
                near(a.stop_value, 0.5 + reader);
                near(a.tests[0].value, 0.25 + reader);
                near(a.tests[1].value, charge + 0.5 + 4.0 * p);
                near(a.policy.value, (0.25 + reader).min(charge + 0.5 + 4.0 * p));
                t.probabilities = None;
                let robust = assess_table(&t).unwrap();
                near(robust.policy.value, 4.25_f64.min(charge + 1.0));
            }
        }
    }

    #[test]
    fn conditional_second_check_is_paid_only_when_useful() {
        let mut t = paired();
        assert_eq!(t.depth, 2);
        let a = assess_table(&t).unwrap();
        near(a.stop_value, 6.0);
        near(a.tests[0].one_step, 6.5);
        near(a.policy.value, 5.25);
        near(a.reduction, 0.75);
        assert_eq!(a.policy.next, "first");
        let pass = &a.policy.outcomes["pass"];
        let fail = &a.policy.outcomes["fail"];
        assert_eq!(pass.next, "second");
        near(pass.value, 3.5);
        assert_eq!(pass.outcomes["pass"].next, "fast");
        assert_eq!(pass.outcomes["fail"].next, "standard");
        assert_eq!(fail.next, "standard");
        assert!(fail.outcomes.is_empty());
        near(fail.value, 6.0);

        t.depth = 1;
        let single = assess_table(&t).unwrap();
        assert_eq!(single.policy.next, "standard");
        near(single.policy.value, 6.0);
        assert!(single.tests.iter().all(|row| row.reduction < 0.0));
        t.depth = 2;
        t.probabilities = None;
        let robust = assess_table(&t).unwrap();
        near(robust.policy.value, 1.0);
        near(robust.policy.outcomes["fail"].value, 0.0);
    }

    #[test]
    fn paired_cost_sweep_stops_on_ties() {
        let mut t = paired();
        for k in 1..=8 {
            let cost = k as f64 / 4.0;
            for test in &mut t.tests {
                test.cost = cost;
            }
            let a = assess_table(&t).unwrap();
            near(a.policy.value, (4.5 + 1.5 * cost).min(6.0));
            assert_eq!(a.policy.outcomes.is_empty(), cost >= 1.0);
        }
    }

    #[test]
    fn dominated_action_does_not_win_a_regret_tie_and_zero_mass_is_never_conditioned_on() {
        let mut t = paired();
        t.actions.insert(
            0,
            DecisionAction {
                id: "waste".into(),
                losses: vec![7.0, 6.0, 6.0, 6.0],
            },
        );
        t.probabilities = None;
        t.tests.clear();
        let a = assess_table(&t).unwrap();
        assert_eq!(a.dominated, ["waste"]);
        assert_eq!(a.policy.next, "standard");

        let mut t = paired();
        t.probabilities = Some(vec![0.0, 0.0, 0.5, 0.5]);
        t.tests[0].cost = 0.0;
        let a = assess_table(&t).unwrap();
        assert_eq!(a.policy.next, "second");
        near(a.policy.value, 3.5);
    }

    #[test]
    fn reject_bad_tables_and_nonfinite_intermediate_costs() {
        let bad: &[fn(&mut DecisionTable)] = &[
            |t| t.depth = 0,
            |t| t.depth = 3,
            |t| t.states.clear(),
            |t| t.states[0] = "01".into(),
            |t| t.states = vec!["state".into(); MAX_ITEMS + 1],
            |t| t.actions.clear(),
            |t| t.tests[0].id = "fast".into(),
            |t| t.actions[0].id = " ".into(),
            |t| t.actions[0].losses.clear(),
            |t| t.actions[0].losses[0] = -1.0,
            |t| t.actions[0].losses[0] = f64::INFINITY,
            |t| t.tests[0].outcomes.clear(),
            |t| t.tests[0].outcomes[0] = "".into(),
            |t| t.tests[0].cost = f64::NAN,
            |t| t.tests[0].cost = -0.1,
            |t| t.probabilities = Some(vec![]),
            |t| t.probabilities = Some(vec![0.1; 4]),
            |t| t.probabilities = Some(vec![-0.1, 0.1, 0.5, 0.5]),
            |t| t.probabilities = Some(vec![f64::NAN; 4]),
            |t| {
                t.tests[0].cost = f64::MAX;
                for a in &mut t.actions {
                    a.losses.fill(f64::MAX);
                }
            },
        ];
        for (index, change) in bad.iter().enumerate() {
            let mut t = paired();
            change(&mut t);
            assert!(assess_table(&t).is_err(), "accepted invalid case {index}");
        }
    }

    #[test]
    fn table_selection_binds_action_identity_and_preserves_owner_override() {
        let mut input = ReasoningInput {
            candidates: vec![
                candidate("standard", ActionKind::Recommend),
                candidate("fast", ActionKind::Recommend),
                candidate("first", ActionKind::Inspect),
                candidate("second", ActionKind::Experiment),
            ],
            table: Some(paired()),
            ..ReasoningInput::default()
        };
        let selected = select_action(&input, &[]).unwrap();
        assert_eq!(selected.action.as_ref().unwrap().id, "first");
        assert!(selected.unknown_consequences.is_empty());
        let wire = toml::to_string(&selected).unwrap();
        assert_eq!(toml::from_str::<Selection>(&wire).unwrap(), selected);

        input.table.as_mut().unwrap().depth = 1;
        assert!(select_action(&input, &[]).unwrap().stop);
        let selected = select_action(&input, &[owner(OwnerStatus::Open)]).unwrap();
        assert_eq!(selected.action.unwrap().kind, ActionKind::Ask);
        assert_eq!(selected.assessment.unwrap().policy.next, "standard");
        assert!(!selected.stop);

        input.candidates[2].outcomes.push(outcome("wrong", None));
        assert!(select_action(&input, &[]).is_err());
        input.candidates[2].outcomes.clear();
        input.candidates[2].kind = ActionKind::Recommend;
        assert!(select_action(&input, &[]).is_err());
        input.candidates[2].kind = ActionKind::Calculate;
        input
            .candidates
            .push(candidate("unmodeled", ActionKind::Experiment));
        assert!(select_action(&input, &[]).is_err());
    }
}
