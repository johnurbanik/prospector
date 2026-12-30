//! Convert a solved comparison to an action without guessing probabilities.
use super::Selection;
use crate::menu::{MenuOutcome, MenuPlan, MenuReport};
use crate::reasoning::{ActionKind, Candidate, Outcome};

pub(super) fn select(report: &MenuReport) -> Selection {
    let mut owners = Vec::new();
    let mut action = Candidate {
        id: "take-result".into(),
        kind: ActionKind::Recommend,
        text: report.summary.clone(),
        reason: "The verified result resolves the modeled choice.".into(),
        owner: None,
        outcomes: Vec::new(),
    };
    let effect = |plan: &Option<MenuPlan>| {
        Some(plan.as_ref().map_or_else(
            || {
                format!(
                    "Changing {} alone cannot make this feasible.",
                    report.target
                )
            },
            |plan| {
                format!(
                    "{} at {} {}.",
                    plan.options.join(" + "),
                    plan.limit,
                    report.target
                )
            },
        ))
    };
    match &report.outcome {
        MenuOutcome::Choice {
            free,
            required,
            require,
        } if free.as_ref().map(|v| v.increase) != required.as_ref().map(|v| v.increase) => {
            let question = format!(
                "Should we require {require}, allow free choice, or reconsider the options?"
            );
            owners.push("required-option".to_string());
            action = Candidate {
                id: "confirm-requirement".into(),
                kind: ActionKind::Ask,
                owner: Some("required-option".into()),
                text: question,
                reason: "The owner policy changes the minimum concession.".into(),
                outcomes: vec![
                    Outcome {
                        label: "Require it".into(),
                        consequence: effect(required),
                    },
                    Outcome {
                        label: "Free choice".into(),
                        consequence: effect(free),
                    },
                ],
            };
        }
        MenuOutcome::Extra {
            unit,
            when,
            steps,
            changes_answer: true,
            ..
        } => {
            let selected = when.join(" + ");
            let outcomes = steps
                .iter()
                .map(|step| Outcome {
                    label: match step.through {
                        Some(last) => format!("{} through {last} {unit}", step.from),
                        None => format!("At least {} {unit}", step.from),
                    },
                    consequence: if step.adds_extra && unit == &report.target {
                        Some("Include the verified extra cost in the proposal.".into())
                    } else {
                        effect(&step.base)
                    },
                })
                .collect();
            action = Candidate {
                id: "bound-extra".into(),
                kind: ActionKind::Inspect,
                owner: None,
                outcomes,
                text: format!(
                    "Look for a guaranteed upper bound on the extra {unit} for {selected}. A single observation cannot certify it."
                ),
                reason: "The cost range changes which plan can be guaranteed.".into(),
            };
        }
        _ => {}
    }
    Selection {
        reason: action.reason.clone(),
        stop: action.kind == ActionKind::Recommend,
        open_owners: owners,
        action: Some(action),
        ..Default::default()
    }
}
