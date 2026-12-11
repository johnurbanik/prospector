//! Simonian Bordered Block-Diagonal Specification & Belief Graph.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

use crate::epistemic::{CredalInterval, ProbeResponse};
use crate::morphology::{ChoiceRef, MorphologicalField, MorphologyCommitments};
use crate::solvers::stnu::TemporalLink;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePhase {
    #[serde(alias = "envelope")]
    #[default]
    PossibilitySpace,
    CommitmentSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DoorKind {
    #[default]
    OneWay,
    TwoWay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DecisionStatus {
    #[default]
    Unprobed,
    Tentative,
    Locked,
    DeferredToSpike,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionNode {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub door_kind: DoorKind,
    #[serde(default)]
    pub status: DecisionStatus,
    #[serde(default)]
    pub candidates: Vec<String>,
    pub selected: Option<String>,
    #[serde(default)]
    pub rationale: String,
    #[serde(default = "default_rank")]
    pub volatility_rank: u8,
    #[serde(default = "default_rank")]
    pub priority_rank: u8,
    pub veto_condition: Option<String>,
}

fn default_rank() -> u8 {
    1
}

/// IBIS + Toulmin + Pollock defeasible argument unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgumentNode {
    pub id: String,
    pub claim: String,
    #[serde(default)]
    pub grounds: Vec<String>,
    #[serde(default)]
    pub warrant: String,
    #[serde(default)]
    pub rebutters: Vec<String>,
    /// Rebutters / undercutters may be free text or the id of another `ArgumentNode` in the
    /// workspace (which then participates as a full argument with its own defeaters).
    #[serde(default)]
    pub undercutters: Vec<String>,
    /// Morphological choices this argument justifies: choosing them requires the argument to be
    /// accepted (IN under grounded semantics).
    #[serde(default)]
    pub supports: Vec<ChoiceRef>,
}

/// Nearly decomposable Simonian sub-assembly encapsulating related decisions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub id: String,
    pub name: String,
    pub purpose: String,
    #[serde(default)]
    pub aggregate_summary: String,
    #[serde(default)]
    pub phase: WorkspacePhase,
    #[serde(default)]
    pub decisions: Vec<DecisionNode>,
    #[serde(default)]
    pub arguments: Vec<ArgumentNode>,
    #[serde(default)]
    pub resource_draws: BTreeMap<String, CredalInterval>,
}

/// Sparse off-diagonal coupling or Goldratt tension cloud between two Modules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seam {
    pub id: String,
    pub source_module_id: String,
    pub target_module_id: String,
    pub interface_contract: String,
    #[serde(default = "default_coupling")]
    pub coupling_strength: String,
    pub unresolved_tension: Option<String>,
}

fn default_coupling() -> String {
    "weak".to_string()
}

/// Global resource conservation budget coupling across all modules (Simon 1962 p. 475).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceBorder {
    pub id: String,
    pub label: String,
    pub ceiling: f64,
    pub unit: String,
    #[serde(default = "default_true")]
    pub hard_limit: bool,
    pub stretch_ceiling: Option<f64>,
    /// True while this ceiling is an unconfirmed seed/LLM guess (Turn-0);
    /// cleared once a user turn confirms/updates the border.
    #[serde(default)]
    pub provisional: bool,
}

fn default_true() -> bool {
    true
}

/// Kruchten (+1) / ClarifyGPT concrete boundary scenario ("unit test for the plan").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioTest {
    pub id: String,
    pub module_id: Option<String>,
    #[serde(alias = "description")]
    pub stimulus: String,
    #[serde(default)]
    pub context: String,
    pub expected_outcome: String,
    #[serde(default)]
    pub is_veto_invariant: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProspectGraph {
    pub id: String,
    pub title: String,
    #[serde(default = "default_domain")]
    pub domain_id: String,
    #[serde(default)]
    pub vision_statement: String,
    #[serde(default)]
    pub non_goals: Vec<String>,
    #[serde(default)]
    pub phase: WorkspacePhase,
    #[serde(default)]
    pub modules: Vec<Module>,
    #[serde(default)]
    pub seams: Vec<Seam>,
    #[serde(default)]
    pub resource_borders: Vec<ResourceBorder>,
    pub morphology: Option<MorphologicalField>,
    /// Locks, n-ary nogoods and per-option border costs layered on `morphology`.
    #[serde(default)]
    pub morphology_commitments: MorphologyCommitments,
    #[serde(default)]
    pub temporal_links: Vec<TemporalLink>,
    #[serde(default)]
    pub scenarios: Vec<ScenarioTest>,
    #[serde(default)]
    pub probe_history: Vec<ProbeResponse>,
}

fn default_domain() -> String {
    "general".to_string()
}

impl ProspectGraph {
    /// Deterministic interval envelope check across global resource borders.
    pub fn check_resource_borders(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for border in &self.resource_borders {
            let mut low_sum = 0.0;
            let mut high_sum = 0.0;
            for module in &self.modules {
                if let Some(draw) = module.resource_draws.get(&border.id) {
                    low_sum += draw.lower;
                    high_sum += draw.upper;
                }
            }
            if low_sum > border.ceiling {
                warnings.push(format!(
                    "HARD OVERRUN on '{}': minimum sum {:.2} {} exceeds ceiling {:.2} {}.",
                    border.label, low_sum, border.unit, border.ceiling, border.unit
                ));
            } else if high_sum > border.ceiling {
                warnings.push(format!(
                    "TAIL RISK on '{}': upper envelope {:.2} {} exceeds ceiling {:.2} {} (min={:.2}).",
                    border.label, high_sum, border.unit, border.ceiling, border.unit, low_sum
                ));
            }
        }
        warnings
    }
}
