//! Simple Temporal Networks with Uncertainty (STNU) Triangular Dynamic Controllability.
//!
//! Grounded in Morris, Muscettola & Vidal (IJCAI 2001): separates controllable `Requirement`
//! links from Nature/vendor-controlled `Contingent` links to catch squeezed schedules and
//! derive conditional execution WAIT rules.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    #[default]
    Requirement,
    Contingent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemporalLink {
    pub id: String,
    pub source_event: String,
    pub target_event: String,
    pub lower: f64,
    pub upper: f64,
    #[serde(default)]
    pub kind: LinkKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuCheckResult {
    pub dynamically_controllable: bool,
    pub tightened_ab_bounds: Option<(f64, f64)>,
    pub wait_rule: Option<String>,
    pub violation_reason: Option<String>,
}

/// Verify Morris et al. (2001, Section 3) triangular STNU reduction.
pub fn check_triangle_stnu(
    ac_contingent: &TemporalLink,
    ab_requirement: &TemporalLink,
    bc_requirement: &TemporalLink,
) -> StnuCheckResult {
    let (x, y) = (ac_contingent.lower, ac_contingent.upper);
    let (p, q) = (ab_requirement.lower, ab_requirement.upper);
    let (u, v) = (bc_requirement.lower, bc_requirement.upper);

    if p + u > x || q + v < y {
        return StnuCheckResult {
            dynamically_controllable: false,
            tightened_ab_bounds: None,
            wait_rule: None,
            violation_reason: Some(format!(
                "Contingent link '{}' [{x}, {y}] is squeezed by requirement window [{}, {}].",
                ac_contingent.id,
                p + u,
                q + v
            )),
        };
    }

    // Follow case (v < 0 => B strictly follows C)
    if v < 0.0 {
        return StnuCheckResult {
            dynamically_controllable: true,
            tightened_ab_bounds: Some((p.max(x - v), q.min(y - u))),
            wait_rule: None,
            violation_reason: None,
        };
    }

    // Precede case (u >= 0 => B executes before/at C without observing C)
    if u >= 0.0 {
        let new_low = p.max(y - v);
        let new_high = q.min(x - u);
        if new_low > new_high {
            return StnuCheckResult {
                dynamically_controllable: false,
                tightened_ab_bounds: None,
                wait_rule: None,
                violation_reason: Some(format!(
                    "Precede reduction [{}, {}] on '{}' is empty: cannot schedule '{}' blindly before contingent '{}'.",
                    y - v,
                    x - u,
                    ab_requirement.id,
                    ab_requirement.target_event,
                    ac_contingent.target_event
                )),
            };
        }
        return StnuCheckResult {
            dynamically_controllable: true,
            tightened_ab_bounds: Some((new_low, new_high)),
            wait_rule: None,
            violation_reason: None,
        };
    }

    // Unordered case (u < 0 <= v) => Morris conditional WAIT rule
    let wait_expiry = y - v;
    let effective_low = p.max(x.min(wait_expiry));
    if effective_low > q || wait_expiry > q {
        return StnuCheckResult {
            dynamically_controllable: false,
            tightened_ab_bounds: None,
            wait_rule: None,
            violation_reason: Some(format!(
                "Conditional wait expiry ({wait_expiry}) exceeds '{}' upper deadline ({q}).",
                ab_requirement.id
            )),
        };
    }

    StnuCheckResult {
        dynamically_controllable: true,
        tightened_ab_bounds: Some((effective_low, q)),
        wait_rule: Some(format!(
            "Hold '{}' until EITHER contingent '{}' completes OR {wait_expiry} time units elapse after '{}'.",
            ab_requirement.target_event, ac_contingent.target_event, ac_contingent.source_event
        )),
        violation_reason: None,
    }
}
