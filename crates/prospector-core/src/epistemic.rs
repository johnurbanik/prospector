//! 4-Tier Epistemic Scale Hierarchy & Expanded-Choice Elicitation Protocol.
//!
//! Grounded in:
//! - Wallsten, Budescu, Zwick & Kemp (1993): 65% convey verbally, 70% receive numerically.
//! - Campbell & Moore (2026): Visual bucket allocation mitigates high-stakes overprecision.
//! - Mahajan et al. (2026) "Mind the Gap": Permitting `RoughlyEqual` and `DependsOn`
//!   boosts Stated-Revealed preference correlation from ~0.2 to ~0.7.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicTier {
    Tier0Crisp,
    Tier1Ordinal,
    Tier2Relative,
    Tier3Cardinal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpandedChoice {
    PreferA,
    PreferB,
    RoughlyEqual,
    DependsOn,
    DeferToSpike,
    /// PR #15: unrecognized free-text answer that carries no explicit
    /// preference signal. Distinct from `RoughlyEqual` (the user actually
    /// said both are acceptable): collapsing unknown prose into
    /// indifference fabricated a preference the user never stated
    /// (Astra audit: "I lean toward X" rendered as "Roughly equal").
    FreeformResponse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeOddsBand {
    Even1x,
    Noticeable3x,
    Strong10x,
    Decisive30xPlus,
}

/// Wolfgang Spohn's ordinal conditional ranking function kappa in {0, 1, 2, ...}.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpohnSurpriseRank {
    pub proposition: String,
    pub kappa: u8,
}

/// Tier-3 imprecise probability or physical-unit envelope [lower, upper].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CredalInterval {
    pub lower: f64,
    pub median: Option<f64>,
    pub upper: f64,
    pub unit: String,
    pub provenance: String,
}

impl CredalInterval {
    pub fn new(lower: f64, upper: f64, unit: impl Into<String>) -> Result<Self, String> {
        if lower > upper {
            return Err(format!("lower ({lower}) cannot exceed upper ({upper})"));
        }
        Ok(Self {
            lower,
            median: None,
            upper,
            unit: unit.into(),
            provenance: "human_prior".to_string(),
        })
    }

    pub fn epistemic_width(&self) -> f64 {
        self.upper - self.lower
    }
}

/// Visual relative mass allocation across mutually exclusive possibilities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BucketAllocation {
    pub buckets: BTreeMap<String, f64>,
}

impl BucketAllocation {
    pub fn normalized(&self) -> BTreeMap<String, f64> {
        let total: f64 = self.buckets.values().map(|v| v.max(0.0)).sum();
        if total <= 0.0 {
            let n = self.buckets.len().max(1) as f64;
            return self
                .buckets
                .keys()
                .map(|k| (k.clone(), 1.0 / n))
                .collect();
        }
        self.buckets
            .iter()
            .map(|(k, v)| (k.clone(), v.max(0.0) / total))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeResponse {
    pub probe_id: String,
    #[serde(default)]
    pub target_node_ids: Vec<String>,
    pub choice: ExpandedChoice,
    /// Stated confidence band, when the answer actually carries one.
    /// `None` for plain freeform prose: free-text answers must never
    /// be badged with a fabricated `noticeable (3x)` strength.
    /// Backwards-compatible: legacy JSON with a `strength` field
    /// still deserializes to `Some(..)`; a missing field is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<RelativeOddsBand>,
    pub depends_condition: Option<String>,
    pub spike_question: Option<String>,
    pub bucket_allocation: Option<BucketAllocation>,
    #[serde(default)]
    pub notes: String,
}

