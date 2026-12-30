//! Stable workspace identities and append-only versions. The enclosing
//! session owns the compare-and-swap revision shared by all clients.
use crate::calculation::{Evaluation, Input, Rule, compute};
use crate::reasoning::{Intent, OwnerChoice, ReasoningInput, Selection, select_action_for};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upper: Option<f64>,
    pub unit: String,
    pub quality: String,
    pub revision: u64,
    pub withdrawn: bool,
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
    pub results: Vec<Checked>,
    pub depends_on: Vec<String>,
    pub sources: Vec<String>,
    pub stale: bool,
    pub archived: bool,
}

impl Decision {
    /// Keep the prescribed owner fork distinct from the model's preferred
    /// technical action. A shared first step cannot close a policy decision.
    pub fn select(&mut self) -> Result<(), String> {
        self.selection = select_action_for(&self.reasoning, &self.owners, self.intent)?;
        Ok(())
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverses: Option<u64>,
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
}
