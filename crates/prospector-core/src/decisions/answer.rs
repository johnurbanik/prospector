use super::{Checked, Decision, History, Status};
use crate::calculation::Status as Verdict;
use crate::joint::{JointClaim, JointStatus};
use crate::reasoning::ActionKind;

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

/// Prefer whole claims. Only shorten a single overlong field if it would
/// otherwise crowd out the whole answer. Never cut through a number or a unit.
fn fit(parts: Vec<String>, question: Option<String>, limit: usize) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut kept = Vec::new();
    let mut left = limit;
    let question = question.filter(|q| !q.is_empty() && words(q) <= limit.saturating_sub(4));
    if let Some(q) = &question {
        left -= words(q)
    }
    for text in parts {
        let text = text.trim();
        if text.is_empty() || !seen.insert(text.to_lowercase()) {
            continue;
        }
        let size = words(text);
        if size <= left {
            kept.push(text.to_string());
            left -= size;
        } else if left > 0 {
            let head = text
                .split_whitespace()
                .take(left)
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(pos) = head.rfind(". ") {
                kept.push(head[..=pos].to_string());
                left -= words(&head[..=pos]);
            } else if kept.is_empty() {
                kept.push(format!("{head}…"));
                left = 0;
            }
        }
    }
    if let Some(q) = question {
        kept.push(q)
    }
    kept.join("\n\n")
}

fn result_line(result: &Checked) -> String {
    format!(
        "{} ({}) — {}",
        result.label,
        result.evaluation.status.as_str(),
        result.evaluation.summary
    )
}

impl Decision {
    /// Keep quantitative prose distinguishable from a replayable calculation.
    pub fn verification_note(&self) -> Option<&'static str> {
        (!self.stale
            && self.results.is_empty()
            && self.comparison.is_none()
            && self.witness.is_none()
            && [&self.recommendation, &self.rationale]
                .iter()
                .any(|s| s.bytes().any(|b| b.is_ascii_digit())))
        .then_some("No replayable calculation is attached to these figures.")
    }

    fn claim_warning(&self) -> Option<String> {
        let blocking = self.open_advice_claim();
        let result = blocking.or_else(|| self.open_claim())?;
        let claim = self.claims.iter().find(|c| c.id == result.id)?;
        let mut note = format!(
            "Claim {} is {} — {} {}",
            claim.id,
            result.status.label(),
            claim.text,
            result.reasons.join(" ")
        );
        if !claim.reverse_if.is_empty() {
            note.push_str(&format!(" Reconsider if {}", claim.reverse_if));
        }
        if blocking.is_none() {
            note.push_str(" This prediction is outside the declared support for the advice.");
        }
        Some(note)
    }

    fn has_open_checks(&self) -> bool {
        self.open_advice_claim().is_some()
            || self
                .results
                .iter()
                .any(|r| r.evaluation.status != Verdict::Met && self.advice_check(&r.id))
            || self
                .witness
                .as_ref()
                .is_some_and(|r| r.status != JointStatus::AlreadyFeasible)
            || self.comparison.as_ref().is_some_and(|r| {
                !matches!(r.outcome, crate::menu::MenuOutcome::Exact { best: Some(_) })
            })
    }

    fn guidance(&self) -> Option<String> {
        // A finite comparison or joint proof supplies its own verdict. Never
        // let an unverified suggestion contradict it or consume its word budget.
        if self.stale
            || self.comparison.is_some()
            || self.witness.is_some()
            || self.recommendation.trim().is_empty()
        {
            return None;
        }
        let open_claim = self.open_advice_claim().is_some();
        if (self.active_condition.is_some() && !open_claim) || !self.has_open_checks() {
            return Some(self.recommendation.clone());
        }
        // An open claim already leads the answer with the missing support.
        if !open_claim
            && self
                .results
                .iter()
                .any(|r| r.evaluation.status == Verdict::Unsupported && self.advice_check(&r.id))
        {
            return None;
        }
        // A proposal can describe a way to respond to a failure. Keep its
        // unverified status attached even when the reader requests a short answer.
        Some(format!(
            "Proposal for review while checks remain open — {}",
            self.recommendation
        ))
    }

    fn joint_summary(&self) -> Option<String> {
        let r = self.witness.as_ref()?;
        let qualifier = match r.claim {
            JointClaim::Robust => "Using every modeled upper bound",
            JointClaim::Optimistic => "Using optimistic lower bounds only",
        };
        let Some(w) = &r.witness else {
            let assumptions = match r.claim {
                JointClaim::Robust => "using the modeled upper bounds",
                JointClaim::Optimistic => "even using optimistic lower bounds",
            };
            return Some(format!(
                "{} {assumptions}. {}",
                if r.status == JointStatus::Impossible {
                    "Changing this limit alone cannot work"
                } else {
                    "This check is unsupported"
                },
                r.reasons.join(" ")
            ));
        };
        let assignment = w
            .assignment
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .join(" + ");
        let totals = w
            .totals
            .iter()
            .map(|t| {
                let usage = if r.claim == JointClaim::Robust {
                    t.upper
                } else {
                    t.lower
                };
                format!("{} {}/{} {}", t.border_id, usage, t.ceiling, t.unit)
            })
            .collect::<Vec<_>>()
            .join(", ");
        let boundary = match (r.passing_ceiling, r.nearest_failing_ceiling) {
            (Some(a), Some(b)) => {
                let unit = w
                    .totals
                    .iter()
                    .find(|v| v.border_id == r.border_id)
                    .map_or("", |v| v.unit.as_str());
                let alone = r
                    .independent_minimum
                    .filter(|v| *v < a)
                    .map(|v| {
                        format!(" The independent minimum of {v} {unit} excludes the other limits.")
                    })
                    .unwrap_or_default();
                format!(
                    "{} needs {a} {unit} on this grid. {b} {unit} fails.{alone} ",
                    r.border_id
                )
            }
            _ => String::new(),
        };
        Some(if boundary.is_empty() {
            format!("{qualifier}, {assignment} fits the checked limits. {totals}.")
        } else {
            format!("{qualifier}, {boundary}{assignment} meets the revised limits. {totals}.")
        })
    }
}

// Lead with a verdict that changed. Among unchanged passing checks the
// smallest relative margin is usually the most consequential one to show.
// The ordering is presentation only. The verdict uses exact arithmetic.
fn relative_margin(r: &Checked) -> f64 {
    let values = &r.evaluation.detail;
    if r.evaluation.status == Verdict::Met
        && let (Some(m), Some(limit)) = (values.get("margin"), values.get("right"))
        && *limit != 0.0
    {
        return (m / limit).abs();
    }
    f64::INFINITY
}

impl History {
    /// Shared order for a short answer and the most relevant Studio check.
    pub fn ordered_checks(&self, id: &str) -> Vec<&Checked> {
        let Some(d) = self.decision(id) else {
            return Vec::new();
        };
        // Committing or navigating away from an applicable alternative
        // doesn't change the check that selected it. Follow the last
        // effective evidence change through those later operations.
        let latest = self.changes.iter().rev().find(|c| {
            c.affected.iter().any(|i| i == id)
                && (d.active_condition.is_none() || !c.facts.is_empty())
        });
        let previous = latest.and_then(|c| {
            self.decisions
                .get(id)?
                .iter()
                .rev()
                .find(|v| v.revision < c.revision)
        });
        let mut checks: Vec<_> = d.results.iter().collect();
        checks.sort_by_key(|r| {
            let changed = latest.is_some_and(|c| r.inputs.keys().any(|key| c.facts.contains(key)));
            let rank = match r.evaluation.status {
                Verdict::Failed | Verdict::Unsupported => 0,
                Verdict::Met => 1,
                Verdict::Unresolved => 2,
            };
            let flipped = changed
                && previous.is_some_and(|prior| {
                    prior
                        .results
                        .iter()
                        .any(|old| old.id == r.id && old.evaluation.status != r.evaluation.status)
                });
            // Nonnegative binary64 values sort by their unsigned representation.
            let primary = r.id == d.primary_check;
            (
                !primary,
                !flipped,
                !changed,
                rank,
                relative_margin(r).to_bits(),
            )
        });
        checks
    }

    /// A preview needs two conclusions. Prefer the constraints actually
    /// changed by the branch over unrelated checks on the current plan.
    pub fn preview_answer(
        &self,
        current: &History,
        id: &str,
        limit: usize,
    ) -> Result<String, String> {
        let proposed = self.decision(id).ok_or("Unknown preview decision.")?;
        let mut parts = vec![if current.workspace_id == "temporary" {
            "Preview only. The temporary decision is unchanged.".to_owned()
        } else {
            "Preview only. The saved decision is unchanged.".to_owned()
        }];
        let Some(saved) = current.decision(id) else {
            let remaining = limit.saturating_sub(words(&parts[0]));
            if remaining > 0 {
                parts.push(self.answer(id, remaining)?);
            }
            return Ok(fit(parts, None, limit));
        };
        let changed = self.changes.last().map(|c| &c.facts);
        let modified = |key: &str| changed.is_some_and(|keys| keys.iter().any(|k| k == key));
        let conclusion = |d: &Decision| {
            if let Some(r) = d.comparison.as_ref().filter(|_| !d.stale) {
                Some(r.summary.clone())
            } else {
                d.joint_summary().or_else(|| d.guidance())
            }
        };
        let mut revised = Vec::new();
        let mut remaining = Vec::new();
        for result in self.ordered_checks(id) {
            let line = result_line(result);
            if result.inputs.keys().any(|key| modified(key))
                || saved.results.iter().find(|old| old.id == result.id) != Some(result)
            {
                let prior = saved.results.iter().find(|old| old.id == result.id);
                let flip = prior.filter(|old| old.evaluation.status != result.evaluation.status);
                revised.push((flip, line))
            } else {
                remaining.push(line)
            }
        }
        // The same check leads Studio and the short response. Unchanged
        // alternatives should not crowd out the owner’s actual requirement.
        let mut revised = revised.into_iter();
        if let Some((flip, first)) = revised.next() {
            if let Some(old) = flip {
                parts.push(format!(
                    "Current result for {} — {}.",
                    old.label,
                    old.evaluation.status.as_str()
                ));
            }
            parts.push(first);
        }
        if let Some(change) = changed {
            for id in change {
                if proposed.sources.contains(id)
                    && let Some(f) = current.fact(id)
                    && !f.withdrawn
                {
                    let value = if let Some(n) = f.value {
                        let high = f.upper.map(|v| format!(" to {v}")).unwrap_or_default();
                        let unit = if f.unit == "1" {
                            String::new()
                        } else {
                            format!(" {}", f.unit)
                        };
                        format!("{id} = {n}{high}{unit}")
                    } else {
                        f.text.trim_end_matches('.').to_owned()
                    };
                    parts.push(format!("Current input — {value}."));
                }
            }
        }
        let proposed_advice = conclusion(proposed);
        let current_advice = conclusion(saved);
        if proposed_advice == current_advice {
            if let Some(c) = proposed_advice {
                parts.push(format!("In both cases — {c}"));
            }
        } else {
            if let Some(c) = proposed_advice {
                parts.push(format!("Under this change — {c}"));
            }
            if let Some(c) = current_advice {
                parts.push(format!("Current decision — {c}"));
            }
        }
        if let Some(note) = proposed.verification_note() {
            parts.push(note.to_string());
        }
        parts.extend(revised.map(|(_, line)| line));
        if proposed.priority != saved.priority {
            parts.push(format!("Proposed priority — {}", proposed.priority));
            if !saved.priority.is_empty() {
                parts.push(format!("Current priority — {}", saved.priority));
            }
        }
        if let Some(c) = &saved.commitment {
            parts.push(format!("Recorded commitment — {c}"));
        }
        if !proposed.next_test.is_empty() {
            parts.push(format!("Next check — {}", proposed.next_test))
        }
        parts.extend(remaining);
        if !proposed.stale
            && proposed.witness.is_none()
            && proposed.comparison.is_none()
            && !proposed.has_open_checks()
            && !proposed.rationale.is_empty()
        {
            parts.push(proposed.rationale.clone());
        }
        if let Some(note) = proposed.claim_warning() {
            parts.insert(1, note);
        }
        Ok(fit(parts, None, limit))
    }

    pub fn answer(&self, id: &str, limit: usize) -> Result<String, String> {
        let d = self.decision(id).ok_or("Unknown decision.")?;
        let mut parts = Vec::new();
        let mut ask = None;
        if let Some(c) = &d.commitment {
            parts.push(match d.status {
                Status::NeedsReview => {
                    format!("Needs review. The earlier commitment remains ‘{c}’.")
                }
                _ => format!("Committed to {c}."),
            });
        }
        let latest = self
            .changes
            .last()
            .filter(|e| e.affected.iter().any(|a| a == id));
        let mut diffs = Vec::new();
        if let Some(change) = latest.filter(|c| c.revision > 1) {
            for key in &change.facts {
                if !d.sources.contains(key) {
                    continue;
                }
                let Some(v) = self.evidence.get(key) else {
                    continue;
                };
                let Some(new) = v.last() else { continue };
                if new.withdrawn {
                    diffs.push(format!("Withdrew {key}. Its value is unknown."));
                } else if v.len() > 1 {
                    let old = &v[v.len() - 2];
                    let changed = match (old.value, new.value) {
                        (Some(a), Some(b))
                            if a != b
                                && !old.withdrawn
                                && new.upper.is_none()
                                && old.upper.is_none() =>
                        {
                            format!("{key} changed from {a} {} to {b} {}.", old.unit, new.unit)
                        }
                        _ => format!("Updated {key}. {}", new.text),
                    };
                    diffs.push(changed);
                }
            }
        }
        if let Some(r) = &d.comparison {
            parts.insert(0, r.summary.clone())
        }
        if let Some(summary) = d.joint_summary() {
            parts.insert(0, summary)
        }
        if !d.priority.trim().is_empty() {
            parts.push(format!("Priority — {}", d.priority))
        }
        let unproven = d.has_open_checks();
        if let Some(guidance) = d.guidance() {
            parts.insert(usize::from(d.commitment.is_some()), guidance);
        }
        if let Some(note) = d.verification_note() {
            parts.push(note.to_string());
        }
        let mut checks = self.ordered_checks(id).into_iter().map(result_line);
        if let Some(first) = checks.next() {
            parts.push(first)
        }
        let mut diffs = diffs.into_iter();
        if let Some(change) = diffs.next() {
            parts.push(change)
        }
        if d.stale {
            if let Some(c) = self
                .ordered_checks(id)
                .into_iter()
                .find(|c| c.evaluation.status == crate::calculation::Status::Failed)
            {
                parts.insert(
                    usize::from(d.commitment.is_some()),
                    format!(
                        "Hold the earlier plan until an alternative satisfies ‘{}’.",
                        c.label
                    ),
                );
            } else {
                parts.push("Hold off on extending the earlier decision. Review what the changed evidence still supports.".into())
            }
        }
        if let Some(next) = checks.next() {
            parts.push(next)
        }
        if !d.next_test.is_empty() {
            parts.push(format!("Next check — {}", d.next_test))
        }
        parts.extend(checks);
        parts.extend(diffs);
        if let Some(a) = &d.selection.action {
            if a.kind == ActionKind::Ask {
                ask = Some(a.text.clone());
                if !d.stale
                    && let Some(step) = &d.selection.immediate
                {
                    parts.push(step.text.clone());
                }
                for o in a.outcomes.iter().filter(|_| d.comparison.is_none()) {
                    if let Some(effect) = &o.consequence {
                        parts.push(format!("{} — {effect}", o.label))
                    }
                }
            } else if !d.stale
                && (a.kind != ActionKind::Recommend
                    || (!unproven && d.witness.is_none() && d.comparison.is_none()))
            {
                parts.push(a.text.clone());
            }
            if d.selection.assessment.is_some() {
                parts.push(d.selection.reason.clone())
            }
        }
        if !unproven && !d.stale && d.witness.is_none() && d.comparison.is_none() {
            parts.push(d.rationale.clone());
        }
        if !d.scope.is_empty() {
            parts.push(format!("Scope — {}", d.scope))
        }
        if let Some(alt) = d.reasoning.alternatives.first() {
            parts.push(format!("Alternative — {alt}"))
        }
        if let Some(test) = d.reasoning.counterexamples.first() {
            parts.push(format!("Could overturn this — {test}"))
        }
        if let Some(event) = d.outcomes.last().filter(|o| o.revision == d.revision) {
            parts.insert(
                0,
                format!(
                    "Prediction — {} Reported {} — {}",
                    event.prediction,
                    event.verdict.label(),
                    event.text
                ),
            );
        }
        if let Some(note) = d.claim_warning() {
            parts.insert(0, note);
        }
        let mut conflicts = Vec::new();
        for sid in &d.sources {
            let peers = self.active_conflicts(sid);
            if !peers.is_empty() {
                conflicts.push(format!("{sid} conflicts with {}", peers.join(", ")));
            }
        }
        if !conflicts.is_empty() {
            parts.insert(
                0,
                format!("Unreconciled evidence conflict — {}.", conflicts.join("; ")),
            );
        }
        if parts.iter().all(|s| s.is_empty()) {
            parts.push(d.objective.clone())
        }
        Ok(fit(parts, ask, limit))
    }
}
