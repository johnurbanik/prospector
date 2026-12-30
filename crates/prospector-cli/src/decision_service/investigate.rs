//! Read-only research suggestions for an evaluated decision. Outcomes are
//! conditional on the other checks retaining their current verdicts.
use prospector_core::calculation::{Rule, Status};
use prospector_core::decisions::{ClaimStatus, Decision, Fact, Kind};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

// Core emits claim results in prerequisite order. Only count open dependents:
// resolving another input cannot repair an already contradicted prediction.
fn affected<'a>(d: &'a Decision, check: Option<&str>, fact: Option<&str>) -> BTreeSet<&'a str> {
    let mut ids = BTreeSet::new();
    for result in &d.claim_results {
        if result.status == ClaimStatus::Unresolved
            && let Some(c) = d.claims.iter().find(|c| c.id == result.id)
            && (c.checks.iter().any(|id| Some(id.as_str()) == check)
                || c.facts.iter().any(|id| Some(id.as_str()) == fact)
                || c.depends_on.iter().any(|id| ids.contains(id.as_str())))
        {
            ids.insert(c.id.as_str());
        }
    }
    ids
}

/// Prefer an explicit change of advice, then the number of open claims
/// touched, then partial mappings. Preserve declaration order on ties.
pub(super) fn plan(decision: &Decision, facts: &[Fact]) -> Option<Value> {
    if decision.archived {
        return None;
    }
    let evidence: BTreeMap<_, _> = facts.iter().map(|f| (f.id.as_str(), f)).collect();
    let support = decision.advice_support();
    let mut best = None;
    let mut offer = |rank, proposal| {
        if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
            best = Some((rank, proposal));
        }
    };
    for check in &decision.checks {
        let Some(result) = decision.results.iter().find(|r| r.id == check.id) else {
            continue;
        };
        if result.evaluation.status != Status::Unresolved || !decision.advice_check(&check.id) {
            continue;
        }
        let branch = |status| {
            decision.contingencies.iter().find(|b| {
                decision.results.iter().all(|r| {
                    let expected = if r.id == check.id {
                        status
                    } else {
                        r.evaluation.status
                    };
                    b.when.get(&r.id) == Some(&expected)
                })
            })
        };
        // NearestRank certifies a formula. It cannot return Failed.
        let alternate = if matches!(check.rule, Rule::NearestRank { .. }) {
            Status::Unresolved
        } else {
            Status::Failed
        };
        let yes = branch(Status::Met);
        let no = branch(alternate);
        let mut claims = affected(decision, Some(&check.id), None);
        claims.retain(|id| support.contains(id));
        let changes = matches!((yes, no), (Some(a), Some(b)) if a.recommendation.trim() != b.recommendation.trim());
        if !changes && claims.is_empty() && yes.is_some() && no.is_some() {
            continue;
        }
        let inputs: Vec<_> = check
            .rule
            .references()
            .into_iter()
            .filter(|id| {
                let Some(input) = evidence.get(id.as_str()).and_then(|f| f.input()) else {
                    return true;
                };
                input.upper.is_some()
                    || !match check.rule {
                        Rule::Exponent { .. } => input.quality == "first_crossing",
                        _ => matches!(input.quality.as_str(), "exact" | "hard_bound"),
                    }
            })
            .collect();
        let request = if inputs.is_empty() {
            "Review the recorded bounds and controls".to_owned()
        } else {
            format!(
                "Obtain sourced measurements or bounds for {}",
                inputs.join(", ")
            )
        };
        let reason = if changes {
            "The recorded recommendations differ when only this check changes."
        } else if !claims.is_empty() {
            "Open claims depend on this requirement. Review them after the check."
        } else {
            "This requirement is unresolved. The effect on the recommendation is not fully mapped."
        };
        let outcomes = [Status::Met, alternate].map(|status| {
            let consequence = branch(status).map_or_else(
                || match status {
                    Status::Met => "This requirement is met. Recheck remaining requirements.",
                    Status::Failed => {
                        "This requirement fails. Review any proposal that requires it."
                    }
                    _ => "The alarm formula remains unverified.",
                },
                |b| b.recommendation.as_str(),
            );
            json!({"label":status.as_str(),"consequence":consequence})
        });
        offer(
            (changes, claims.len(), yes.is_some() || no.is_some()),
            json!({
                "decision_id": decision.id, "fact_ids": inputs, "check_ids": [&check.id],
                "claim_ids": claims, "question": format!("{request} to resolve ‘{}’.", check.label),
                "rationale": format!("{reason} Assume other check results stay fixed. {}", result.evaluation.summary),
                "outcomes": outcomes
            }),
        );
    }
    // Direct qualitative evidence can block claims without an arithmetic rule.
    for id in decision
        .claims
        .iter()
        .flat_map(|c| &c.facts)
        .collect::<BTreeSet<_>>()
    {
        if evidence
            .get(id.as_str())
            .is_some_and(|f| !f.withdrawn && matches!(f.kind, Kind::Observed | Kind::Supplied))
        {
            continue;
        }
        let mut claims = affected(decision, None, Some(id));
        claims.retain(|id| support.contains(id));
        if !claims.is_empty() {
            offer(
                (false, claims.len(), false),
                json!({
                    "decision_id": decision.id, "fact_ids": [id], "check_ids": [], "claim_ids": claims,
                    "question": format!("Can a source verify ‘{id}’ within the decision scope?"),
                    "rationale": "Open claims depend on this unverified evidence.",
                    "outcomes": [
                        {"label":"verified","consequence":"Review the linked claims against the new source."},
                        {"label":"refuted","consequence":"Revise claims that rely on this premise."}
                    ]
                }),
            );
        }
    }
    best.map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prospector_core::calculation::{Expr, Op};
    use prospector_core::decisions::{Check, Claim, ClaimResult, Contingency, History};

    fn fixture() -> (Decision, Vec<Fact>) {
        let limit = Fact {
            id: "limit".into(),
            value: Some(10.0),
            unit: "ms".into(),
            quality: "exact".into(),
            source: "spec".into(),
            quote: "10 ms".into(),
            ..Default::default()
        };
        let mut history = History::default();
        history
            .evidence
            .insert(limit.id.clone(), vec![limit.clone()]);
        let mut d = Decision::default();
        for id in ["first", "second", "limit"] {
            let check = Check {
                id: id.into(),
                label: id.into(),
                rule: Rule::Compare {
                    left: Expr::Fact(id.into()),
                    op: Op::Le,
                    right: Expr::Fact("limit".into()),
                },
            };
            d.results.push(history.evaluate(&check));
            d.checks.push(check);
        }
        (d, vec![limit])
    }

    #[test]
    fn prefers_a_change_in_advice_and_ignores_other_configurations() {
        use Status::{Failed, Met, Unresolved};
        let (mut d, facts) = fixture();
        for (first, second, advice) in [
            (Met, Met, "wrong"),
            (Unresolved, Met, "ship"),
            (Unresolved, Failed, "hold"),
        ] {
            d.contingencies.push(Contingency {
                when: BTreeMap::from([
                    ("first".into(), first),
                    ("second".into(), second),
                    ("limit".into(), Met),
                ]),
                recommendation: advice.into(),
                next_test: "review".into(),
            });
        }
        let p = plan(&d, &facts).unwrap();
        assert_eq!(p["fact_ids"], json!(["second"]));
        assert_eq!(p["check_ids"], json!(["second"]));
        assert_eq!(p["outcomes"][0]["consequence"], "ship");
        assert_eq!(p["outcomes"][1]["consequence"], "hold");
        d.contingencies[2].recommendation = "ship".into();
        assert_eq!(plan(&d, &facts).unwrap()["check_ids"], json!(["first"]));
    }

    #[test]
    fn ranks_open_dependencies_and_skips_unrelated_sources() {
        let (mut d, facts) = fixture();
        d.sources.push("unrelated".into());
        d.claims = vec![
            Claim {
                id: "a".into(),
                facts: vec!["unverified".into()],
                ..Default::default()
            },
            Claim {
                id: "b".into(),
                depends_on: vec!["a".into()],
                ..Default::default()
            },
        ];
        d.claim_results = d
            .claims
            .iter()
            .map(|c| ClaimResult {
                id: c.id.clone(),
                status: ClaimStatus::Unresolved,
                reasons: vec![],
            })
            .collect();
        let p = plan(&d, &facts).unwrap();
        assert_eq!(p["claim_ids"], json!(["a", "b"]));
        assert_eq!(p["fact_ids"], json!(["unverified"]));
        d.advice_claims = vec!["a".into()];
        assert_eq!(plan(&d, &facts).unwrap()["claim_ids"], json!(["a"]));
        d.claims[1].depends_on.clear();
        d.claims[1].checks.push("first".into());
        d.claims[0].facts.clear();
        assert_eq!(plan(&d, &facts).unwrap()["check_ids"], json!(["second"]));
        d.advice_claims.clear();
        d.claims.clear();
        d.claim_results.clear();
        d.checks.drain(..2);
        d.results.drain(..2);
        assert!(plan(&d, &facts).is_none());
    }
}
