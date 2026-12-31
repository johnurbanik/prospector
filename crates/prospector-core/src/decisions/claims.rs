//! Explicit dependencies between assertions. A supported result describes
//! linked evidence and predicates, never an automatic proof of free prose.
use super::{Decision, History, Kind, validate_id};
use crate::calculation::Status as Verdict;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub facts: Vec<String>,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub reverse_if: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Supported,
    Unresolved,
    Contradicted,
}

impl ClaimStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Unresolved => "unresolved",
            Self::Contradicted => "contradicted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimResult {
    pub id: String,
    pub status: ClaimStatus,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeVerdict {
    Confirmed,
    Contradicted,
    Inconclusive,
}

impl OutcomeVerdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Contradicted => "contradicted",
            Self::Inconclusive => "inconclusive",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeReport {
    pub claim_id: String,
    pub verdict: OutcomeVerdict,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomeRecord {
    pub revision: u64,
    pub prediction: String,
    pub claim_id: String,
    pub verdict: OutcomeVerdict,
    pub text: String,
}

fn distinct(ids: &[String]) -> bool {
    ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
}

impl Decision {
    pub(super) fn validate_claims(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for c in &self.claims {
            validate_id(&c.id)?;
            if !ids.insert(&c.id)
                || c.text.trim().is_empty()
                || (c.facts.is_empty() && c.checks.is_empty() && c.depends_on.is_empty())
                || !distinct(&c.facts)
                || !distinct(&c.checks)
                || !distinct(&c.depends_on)
                || c.facts.iter().any(|id| !self.sources.contains(id))
                || c.checks
                    .iter()
                    .any(|id| !self.checks.iter().any(|k| k.id == *id))
            {
                return Err(format!(
                    "Claim '{}' needs a unique ID, concise text and distinct existing sources, checks or prerequisites.",
                    c.id
                ));
            }
        }
        if !distinct(&self.advice_claims) || self.advice_claims.iter().any(|id| !ids.contains(id)) {
            return Err("Advice requires distinct, existing claim IDs.".into());
        }
        self.claim_order().map(|_| ())
    }

    fn claim_order(&self) -> Result<Vec<&Claim>, String> {
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        while order.len() < self.claims.len() {
            let next = self
                .claims
                .iter()
                .find(|c| !seen.contains(&c.id) && c.depends_on.iter().all(|id| seen.contains(id)))
                .ok_or("Claim dependencies must refer to existing claims and contain no cycle.")?;
            seen.insert(&next.id);
            order.push(next);
        }
        Ok(order)
    }

    pub(super) fn record_outcome(
        &mut self,
        report: &OutcomeReport,
        revision: u64,
    ) -> Result<(), String> {
        let c = self
            .claims
            .iter()
            .find(|c| c.id == report.claim_id)
            .ok_or("Choose an existing prediction before recording its outcome.")?;
        if report.text.trim().is_empty() {
            return Err("Describe the observed outcome.".into());
        }
        self.outcomes.push(OutcomeRecord {
            revision,
            prediction: c.text.clone(),
            claim_id: c.id.clone(),
            verdict: report.verdict,
            text: report.text.clone(),
        });
        Ok(())
    }

    // A branch table, literal cost model or graph comparison can rely on
    // inputs beyond the declared prediction. Keep their full evidence gate.
    fn scoped_advice(&self) -> bool {
        !self.advice_claims.is_empty()
            && self.contingencies.is_empty()
            && self.menu.is_none()
            && self.joint.is_none()
    }

    /// Predictions that gate advice, including transitive prerequisites.
    pub fn advice_support(&self) -> BTreeSet<&str> {
        if !self.scoped_advice() {
            return self.claims.iter().map(|c| c.id.as_str()).collect();
        }
        let mut pending: Vec<_> = self.advice_claims.iter().map(String::as_str).collect();
        let mut support = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if support.insert(id)
                && let Some(c) = self.claims.iter().find(|c| c.id == id)
            {
                pending.extend(c.depends_on.iter().map(String::as_str));
            }
        }
        support
    }

    pub fn advice_check(&self, id: &str) -> bool {
        if !self.scoped_advice() {
            return true;
        }
        let support = self.advice_support();
        let mut linked = false;
        for c in &self.claims {
            if c.checks.iter().any(|key| key == id) {
                linked = true;
                if support.contains(c.id.as_str()) {
                    return true;
                }
            }
        }
        !linked
    }

    /// Only evidence used exclusively by explicitly separate predictions
    /// may change without reopening the decision. Unclassified sources and
    /// standalone checks remain requirements.
    pub(super) fn advice_uses_changes(&self, changed: &[String]) -> bool {
        let relevant = self.sources.iter().filter(|id| changed.contains(id));
        if !self.scoped_advice() {
            return relevant.count() != 0;
        }
        let support = self.advice_support();
        for id in relevant {
            let mut classified = false;
            for c in &self.claims {
                if c.facts.contains(id) {
                    classified = true;
                    if support.contains(c.id.as_str()) {
                        return true;
                    }
                }
            }
            for check in &self.checks {
                if check.rule.references().contains(id) {
                    classified = true;
                    if self.advice_check(&check.id) {
                        return true;
                    }
                }
            }
            if !classified {
                return true;
            }
        }
        false
    }

    fn first_open(&self, include: impl Fn(&ClaimResult) -> bool) -> Option<&ClaimResult> {
        self.claim_results
            .iter()
            .find(|r| r.status == ClaimStatus::Contradicted && include(r))
            .or_else(|| {
                self.claim_results
                    .iter()
                    .find(|r| r.status == ClaimStatus::Unresolved && include(r))
            })
    }

    pub(super) fn open_claim(&self) -> Option<&ClaimResult> {
        self.first_open(|_| true)
    }

    pub fn open_advice_claim(&self) -> Option<&ClaimResult> {
        if !self.scoped_advice() {
            return self.open_claim();
        }
        let support = self.advice_support();
        self.first_open(|r| support.contains(r.id.as_str()))
    }

    pub fn has_open_claims(&self) -> bool {
        self.open_claim().is_some()
    }

    pub(super) fn evaluate_claims(&mut self, history: &History) -> Result<(), String> {
        let mut results: Vec<ClaimResult> = Vec::with_capacity(self.claims.len());
        for claim in self.claim_order()? {
            let mut contradicted = false;
            let mut reasons = Vec::new();
            // Direct evidence is a qualitative binding. Corrections need
            // review unless undo restores the same contents. Arithmetic
            // dependencies instead follow the result of the rerun check.
            let start = history
                .decisions
                .get(&self.id)
                .into_iter()
                .flatten()
                .find(|d| d.claims.contains(claim))
                .map_or(self.revision, |d| d.revision);
            for id in &claim.facts {
                let Some(fact) = history.fact(id) else {
                    reasons.push(format!("{id} lacks active evidence."));
                    continue;
                };
                let conflicts = history.active_conflicts(id);
                if !conflicts.is_empty() {
                    reasons.push(format!(
                        "{id} conflicts with active evidence {}.",
                        conflicts.join(", ")
                    ));
                }
                if !matches!(fact.kind, Kind::Observed | Kind::Supplied) {
                    reasons.push(format!("{id} is unverified."));
                } else if fact.revision > start {
                    let original = history.evidence[id]
                        .iter()
                        .rev()
                        .find(|f| f.revision <= start);
                    let mut comparable = fact.clone();
                    comparable.revision = original.map_or(0, |f| f.revision);
                    if original != Some(&comparable) {
                        reasons.push(format!("{id} changed since this claim was made."));
                    }
                }
            }
            for id in &claim.checks {
                let check = self
                    .results
                    .iter()
                    .find(|r| r.id == *id)
                    .ok_or("Unknown claim check.")?;
                for fid in check.inputs.keys() {
                    if !claim.facts.contains(fid) {
                        let conflicts = history.active_conflicts(fid);
                        if !conflicts.is_empty() {
                            reasons.push(format!(
                                "{fid} conflicts with active evidence {}.",
                                conflicts.join(", ")
                            ));
                        }
                    }
                }
                if check.evaluation.status != Verdict::Met {
                    contradicted |= check.evaluation.status == Verdict::Failed;
                    reasons.push(format!("{id} is {}.", check.evaluation.status.as_str()));
                }
            }
            for id in &claim.depends_on {
                if results
                    .iter()
                    .any(|r| r.id == *id && r.status != ClaimStatus::Supported)
                {
                    reasons.push(format!("Prerequisite {id} needs review."));
                }
            }
            // Owner observations may refute a prediction. Reporting success
            // cannot restore withdrawn evidence or establish a guarantee.
            for event in self
                .outcomes
                .iter()
                .filter(|e| e.claim_id == claim.id && e.prediction == claim.text)
            {
                if event.verdict != OutcomeVerdict::Confirmed {
                    contradicted |= event.verdict == OutcomeVerdict::Contradicted;
                    reasons.push(format!(
                        "Reported {} at revision {}.",
                        event.verdict.label(),
                        event.revision
                    ));
                }
            }
            let status = if contradicted {
                ClaimStatus::Contradicted
            } else if reasons.is_empty() {
                ClaimStatus::Supported
            } else {
                ClaimStatus::Unresolved
            };
            results.push(ClaimResult {
                id: claim.id.clone(),
                status,
                reasons,
            });
        }
        self.claim_results = results;
        Ok(())
    }
}
