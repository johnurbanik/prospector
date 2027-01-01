//! Stable workspace identities and append-only versions. The enclosing
//! session owns the compare-and-swap revision shared by all clients.
use crate::calculation::{Evaluation, Input, Rule, compute};
use crate::reasoning::{Intent, OwnerChoice, ReasoningInput, Selection, select_action_for};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod choice;
mod claims;
pub use choice::ChoiceChange;
pub use claims::{Claim, ClaimResult, ClaimStatus, OutcomeRecord, OutcomeReport, OutcomeVerdict};
mod revise;
pub use revise::{Patch, apply_limit, validate_contingencies, validate_id};
mod answer;
pub mod graph_bridge;
mod menu_action;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Supplied,
    Observed,
    Assumption,
    Unresolved,
    Derived,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Who reported a finding and how they say they checked it. The workspace
/// records these values verbatim. It does not rerun the script, so they never
/// raise the standing of a fact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Provenance {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub worker_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub spike_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub script_digest: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub verification_note: String,
}

/// Only the relevant evidence is retained. Each revision includes its own
/// attribution, so a correction cannot make an old claim look newly verified.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fact {
    pub id: String,
    pub text: String,
    pub kind: Kind,
    pub quote: String,
    pub source: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub auxiliary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts_with: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    pub unit: String,
    pub quality: String,
    pub revision: u64,
    pub withdrawn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

impl Fact {
    /// Assumptions, unsupported derivations and withdrawn observations cannot
    /// be promoted into certified inputs by simply labelling them "exact".
    pub fn input(&self) -> Option<Input> {
        if self.withdrawn
            || !matches!(self.kind, Kind::Observed | Kind::Supplied)
            || self.quote.trim().is_empty()
            || self.source.trim().is_empty()
        {
            return None;
        }
        Some(Input {
            value: self.value?,
            upper: self.upper,
            unit: self.unit.clone(),
            quality: self.quality.clone(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub label: String,
    pub rule: Rule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    pub id: String,
    pub label: String,
    pub inputs: BTreeMap<String, u64>,
    #[serde(flatten)]
    pub evaluation: Evaluation,
}

/// Advice is interpreted by the author. Only the applicability of a branch
/// is checked by the solver. Every branch names all checks so an unmodeled
/// outcome cannot silently inherit a recommendation from a passing case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contingency {
    pub when: BTreeMap<String, crate::calculation::Status>,
    pub recommendation: String,
    pub next_test: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Open,
    Committed,
    NeedsReview,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Decision {
    pub id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<Claim>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub advice_claims: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub claim_results: Vec<ClaimResult>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<OutcomeRecord>,
    pub objective: String,
    pub priority: String,
    pub revision: u64,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commitment: Option<String>,
    pub recommendation: String,
    pub rationale: String,
    pub scope: String,
    pub next_test: String,
    pub intent: Intent,
    pub reasoning: ReasoningInput,
    pub owners: Vec<OwnerChoice>,
    pub selection: Selection,
    pub checks: Vec<Check>,
    /// The requirement the current question is about. It only affects
    /// presentation. Every other check remains active and replayable.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub primary_check: String,
    pub results: Vec<Checked>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contingencies: Vec<Contingency>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_condition: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu: Option<crate::menu::MenuSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<crate::menu::MenuReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<crate::joint::JointRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<crate::joint::JointResult>,
    pub depends_on: Vec<String>,
    pub sources: Vec<String>,
    pub stale: bool,
    pub archived: bool,
}

impl Decision {
    /// Keep the prescribed owner fork distinct from the model's preferred
    /// technical action. A shared first step cannot close a policy decision.
    pub fn select(&mut self) -> Result<(), String> {
        let inferred = self.inferred_actions();
        self.selection = select_action_for(
            inferred.as_ref().unwrap_or(&self.reasoning),
            &self.owners,
            self.intent,
        )?;
        if let Some(report) = &self.comparison
            && self.reasoning.candidates.is_empty()
            && self.reasoning.table.is_none()
            && self.owners.is_empty()
        {
            self.selection = menu_action::select(report);
        }
        Ok(())
    }

    /// Construct a disposable model. Rebuild it after every edit, so no
    /// inferred recommendation can survive a correction as a host proposal.
    fn inferred_actions(&self) -> Option<ReasoningInput> {
        use crate::calculation::Status as Verdict;
        use crate::reasoning::{ActionKind, Candidate, Outcome};
        if self.stale
            || self.archived
            || self.menu.is_some()
            || self.joint.is_some()
            || self.reasoning.table.is_some()
            || !self.reasoning.candidates.is_empty()
        {
            return None;
        }
        let mut input = self.reasoning.clone();
        let mut add = |id: &str, kind, text: &str, reason: &str, outcomes| {
            // The surrounding decision accepts longer prose than a candidate.
            // Never truncate a qualification or reject an older workspace.
            if input.candidates.len() < 64 && !text.trim().is_empty() && text.len() <= 2048 {
                input.candidates.push(Candidate {
                    id: id.into(),
                    kind,
                    text: text.into(),
                    reason: reason.into(),
                    owner: None,
                    outcomes,
                });
            }
        };
        let advisory = !self.stale
            && self.open_advice_claim().is_none()
            && (self.active_condition.is_some()
                || self
                    .results
                    .iter()
                    .filter(|r| self.advice_check(&r.id))
                    .all(|c| c.evaluation.status == Verdict::Met));
        // Only compare branches differing in one unresolved requirement.
        // A consequence from another configuration is not a valid prediction.
        for (i, check) in
            self.results.iter().enumerate().filter(|(_, c)| {
                self.advice_check(&c.id) && c.evaluation.status == Verdict::Unresolved
            })
        {
            let outcomes: Vec<_> = [Verdict::Met, Verdict::Failed]
                .into_iter()
                .map(|status| {
                    let branch = self.contingencies.iter().find(|b| {
                        self.results.iter().all(|other| {
                            let expected = if other.id == check.id {
                                status
                            } else {
                                other.evaluation.status
                            };
                            b.when.get(&other.id) == Some(&expected)
                        })
                    });
                    Outcome {
                        label: status.as_str().into(),
                        consequence: branch
                            .map(|b| &b.recommendation)
                            .filter(|s| !s.trim().is_empty() && s.len() <= 2048)
                            .cloned(),
                    }
                })
                .collect();
            if outcomes.iter().any(|o| o.consequence.is_some()) || self.next_test.trim().is_empty()
            {
                add(
                    &format!("resolve-{i}"),
                    ActionKind::Inspect,
                    &format!("Resolve the evidence for ‘{}’.", check.label),
                    "Compare the supported outcomes with the other requirements held fixed.",
                    outcomes,
                );
            }
        }
        if advisory {
            add(
                "advice",
                ActionKind::Recommend,
                &self.recommendation,
                "Use the current proposal within its stated scope.",
                vec![],
            );
        }
        if let Some(case) = self.reasoning.counterexamples.first() {
            add(
                "challenge",
                ActionKind::Challenge,
                &format!("Could overturn this — {case}"),
                "The proposed counterexample tests the recommendation.",
                vec![],
            );
        }
        if let Some(alternative) = self.reasoning.alternatives.first() {
            add(
                "alternative",
                ActionKind::Explore,
                &format!("Alternative — {alternative}"),
                "Compare this alternative against the same constraints.",
                vec![],
            );
        }
        if !self.next_test.trim().is_empty() {
            add(
                "next-check",
                ActionKind::Inspect,
                &format!("Next check — {}", self.next_test),
                "The proposed check has no explicit outcome mapping.",
                vec![],
            );
        } else if !advisory
            && let Some(result) = self
                .results
                .iter()
                .filter(|r| self.advice_check(&r.id))
                .find(|r| matches!(r.evaluation.status, Verdict::Failed | Verdict::Unsupported))
        {
            let failed = result.evaluation.status == Verdict::Failed;
            let (kind, text) = if failed {
                (
                    ActionKind::Explore,
                    format!("Find a design that also satisfies ‘{}’.", result.label),
                )
            } else {
                (
                    ActionKind::Inspect,
                    format!(
                        "Check the assumptions behind ‘{}’ before relying on it.",
                        result.label
                    ),
                )
            };
            add(
                "review",
                kind,
                &text,
                "The current evidence cannot justify the proposed guarantee.",
                vec![],
            );
        }
        Some(input)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Change {
    pub revision: u64,
    pub kind: String,
    pub decision_id: String,
    pub affected: Vec<String>,
    pub facts: Vec<String>,
    pub summary: String,
    pub previous_focus: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<crate::models::ResourceBorder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<ChoiceChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverses: Option<u64>,
}

/// Spatial annotations live outside the solver graph. Moving a sticky note
/// cannot turn it into an asserted fact, commitment or resource constraint.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sketch {
    pub positions: BTreeMap<String, [f64; 2]>,
    pub notes: Vec<crate::models::BoardNode>,
    pub edges: Vec<crate::models::BoardEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct History {
    pub version: u32,
    pub workspace_id: String,
    pub focus: String,
    pub decisions: BTreeMap<String, Vec<Decision>>,
    pub evidence: BTreeMap<String, Vec<Fact>>,
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub layouts: BTreeMap<String, Sketch>,
    /// The host interprets this local-only extension. It never enters a
    /// solver prompt, guest session or compiled decision.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub experiments: String,
}

impl Default for History {
    fn default() -> Self {
        Self {
            version: 1,
            workspace_id: String::new(),
            focus: String::new(),
            decisions: BTreeMap::new(),
            evidence: BTreeMap::new(),
            changes: Vec::new(),
            layouts: BTreeMap::new(),
            experiments: String::new(),
        }
    }
}

impl History {
    pub fn evaluate(&self, check: &Check) -> Checked {
        let mut inputs = BTreeMap::new();
        let mut values = BTreeMap::new();
        for id in check.rule.references() {
            if let Some(fact) = self.evidence.get(&id).and_then(|v| v.last()) {
                inputs.insert(id.clone(), fact.revision);
                if let Some(input) = fact.input() {
                    values.insert(id, input);
                }
            }
        }
        Checked {
            id: check.id.clone(),
            label: check.label.clone(),
            inputs,
            evaluation: compute(&check.rule, &values),
        }
    }
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
    pub fn decision(&self, id: &str) -> Option<&Decision> {
        self.decisions.get(id)?.last().filter(|d| !d.archived)
    }
    pub fn current(&self) -> impl Iterator<Item = &Decision> {
        self.decisions
            .values()
            .filter_map(|v| v.last())
            .filter(|d| !d.archived)
    }
    pub fn facts(&self) -> impl Iterator<Item = &Fact> {
        self.evidence.values().filter_map(|v| v.last())
    }
    pub fn fact(&self, id: &str) -> Option<&Fact> {
        self.evidence.get(id)?.last().filter(|f| !f.withdrawn)
    }

    pub fn is_superseded(&self, id: &str) -> bool {
        self.facts()
            .any(|f| !f.withdrawn && f.supersedes.as_deref() == Some(id))
    }

    /// Active, non-withdrawn, non-superseded facts contradicting `id`.
    pub fn active_conflicts(&self, id: &str) -> Vec<String> {
        let Some(fact) = self.fact(id) else {
            return Vec::new();
        };
        if self.is_superseded(id) {
            return Vec::new();
        }
        let mut peers = std::collections::BTreeSet::new();
        for peer in &fact.conflicts_with {
            if self.fact(peer).is_some() && !self.is_superseded(peer) {
                peers.insert(peer.clone());
            }
        }
        for other in self.facts() {
            if !other.withdrawn
                && other.id != id
                && !self.is_superseded(&other.id)
                && other.conflicts_with.iter().any(|p| p == id)
            {
                peers.insert(other.id.clone());
            }
        }
        peers.into_iter().collect()
    }

    /// Canonical list of all active contradicting fact pairs `(a, b)` with `a < b`.
    pub fn all_active_contradictions(&self) -> Vec<(String, String)> {
        let mut pairs = std::collections::BTreeSet::new();
        for fact in self.facts() {
            if fact.withdrawn || self.is_superseded(&fact.id) {
                continue;
            }
            for peer in self.active_conflicts(&fact.id) {
                let pair = if fact.id < peer {
                    (fact.id.clone(), peer)
                } else {
                    (peer, fact.id.clone())
                };
                pairs.insert(pair);
            }
        }
        pairs.into_iter().collect()
    }

    /// Count of transitive downstream live decisions depending on `id`.
    pub fn downstream_count(&self, id: &str) -> usize {
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for d in self.current() {
            for parent in &d.depends_on {
                children.entry(parent.as_str()).or_default().push(d.id.as_str());
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            if let Some(nexts) = children.get(cur) {
                for &nxt in nexts {
                    if nxt != id && seen.insert(nxt) {
                        stack.push(nxt);
                    }
                }
            }
        }
        seen.len()
    }
}
