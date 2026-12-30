//! Route unambiguous owner acts locally. Never infer an authorization from
//! a suggestion, a quotation, a model output or a conditional sentence.
use super::{Fact, Intent, Patch, Request, Session};
use prospector_core::decisions::Kind;

/// A local action must be a short selection, not a clause assigning the
/// preference to someone else or setting a condition for later. Longer
/// statements can be recorded verbatim through the explicit controls.
fn bare_choice(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.split_whitespace().count() <= 8
        && value.chars().all(|c| {
            c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '_' | '+' | '/' | '.')
        })
        && !value.split(|c: char| !c.is_alphabetic()).any(|w| {
            matches!(
                w,
                "as" | "on"
                    | "in"
                    | "for"
                    | "to"
                    | "per"
                    | "by"
                    | "from"
                    | "given"
                    | "according"
                    | "under"
                    | "where"
                    | "wherever"
                    | "while"
                    | "whenever"
                    | "assuming"
                    | "supposing"
                    | "depends"
                    | "contingent"
                    | "subject"
                    | "unless"
                    | "apparently"
                    | "reportedly"
                    | "conditionally"
                    | "only"
                    | "otherwise"
                    | "except"
                    | "until"
                    | "pending"
                    | "says"
                    | "said"
                    | "told"
                    | "requires"
                    | "asks"
                    | "asked"
            )
        })
}

fn direct_comparison(line: &str) -> bool {
    let Some((left, right)) = line.split_once(" matters more than ") else {
        return false;
    };
    let left = left
        .strip_prefix("for me, ")
        .or_else(|| left.strip_prefix("to me, "))
        .unwrap_or(left);
    let right = right
        .strip_suffix(" for me")
        .or_else(|| right.strip_suffix(" to me"))
        .unwrap_or(right);
    bare_choice(left)
        && bare_choice(right)
        && !right.contains(" matters more than ")
        && ![
            "my ",
            "our ",
            "according ",
            "he ",
            "she ",
            "they ",
            "your ",
            "the team ",
            "the board ",
        ]
        .iter()
        .any(|prefix| left.starts_with(prefix))
        && left.split_whitespace().count() <= 6
        && right.split_whitespace().count() <= 6
        && !line.split_whitespace().any(|w| {
            matches!(
                w,
                "says"
                    | "think"
                    | "thinks"
                    | "thought"
                    | "claims"
                    | "believes"
                    | "believed"
                    | "suggests"
                    | "suggested"
                    | "felt"
                    | "feels"
                    | "told"
                    | "argues"
                    | "wrote"
                    | "insists"
                    | "wants"
                    | "agrees"
                    | "wonders"
                    | "that"
                    | "whether"
                    | "their"
                    | "according"
            )
        })
}

pub(super) fn route(req: &mut Request, state: &Session, id: &str) -> Option<String> {
    if req.action != "decide" || req.patch.is_some() {
        return None;
    }
    let text = req.text.trim();
    let lower = text.to_lowercase();
    if req.intent == Intent::Advise {
        if ["challenge", "stress-test", "stress test", "poke holes"]
            .iter()
            .any(|s| lower.starts_with(s))
        {
            req.intent = Intent::Challenge;
        } else if ["investigate", "test whether", "find out"]
            .iter()
            .any(|s| lower.starts_with(s))
        {
            req.intent = Intent::Investigate;
        }
    }
    let current = state.decisions.decision(id)?;
    let line = lower.trim_end_matches(['.', '!']);
    if matches!(
        line,
        "undo" | "undo that" | "undo that change" | "undo the last change" | "undo my last change"
    ) {
        req.action = "undo".into();
        return None;
    }
    let what_if = [
        "what if ",
        "what happens if ",
        "suppose ",
        "hypothetically ",
    ]
    .iter()
    .any(|s| line.starts_with(s));
    let commitment = [
        "go with ",
        "let's go with ",
        "i choose ",
        "i commit to ",
        "commit to ",
    ]
    .into_iter()
    .find(|prefix| line.starts_with(prefix));
    let priority = line.starts_with("prioritize ") || line.contains(" matters more than ");
    if !what_if && (commitment.is_some() || priority) {
        // A bare comparison can state the owner's priority. Quoted,
        // attributed or conditional preferences need the owner's own answer.
        let direct = if let Some(prefix) = commitment {
            !priority && bare_choice(&line[prefix.len()..])
        } else if let Some(value) = line.strip_prefix("prioritize ") {
            bare_choice(value)
        } else {
            direct_comparison(line)
        };
        let ambiguous = !direct
            || line.contains(['?', '\n', '\r', ';', '“', '”', '"', ':', '‘', '’', '`'])
            || line.strip_prefix("let's ").unwrap_or(line).contains('\'')
            || [
                ". ",
                "n't ",
                "n’t ",
                " not ",
                " disagree ",
                " said ",
                " says ",
                " tell me ",
            ]
            .iter()
            .any(|s| line.contains(s))
            || line.split(|c: char| !c.is_alphabetic()).any(|word| {
                matches!(
                    word,
                    "if" | "unless"
                        | "whether"
                        | "perhaps"
                        | "or"
                        | "but"
                        | "instead"
                        | "rather"
                        | "assuming"
                        | "might"
                        | "maybe"
                        | "possibly"
                        | "provided"
                        | "suppose"
                        | "should"
                        | "could"
                        | "would"
                        | "never"
                        | "not"
                        | "unsure"
                        | "once"
                        | "after"
                        | "before"
                        | "until"
                        | "when"
                        | "pending"
                        | "subject"
                        | "awaiting"
                        | "providing"
                        | "depending"
                        | "contingent"
                        | "conditional"
                        | "requires"
                        | "approval"
                        | "approves"
                        | "approved"
                        | "without"
                        | "hypothetically"
                        | "imagine"
                        | "except"
                        | "otherwise"
                )
            });
        if ambiguous {
            return Some(if commitment.is_some() {
                "Are you committing to one option now, or would you like to compare possibilities?"
            } else {
                "Which priority, if any, should I record for this decision?"
            }.into());
        }
        if let Some(prefix) = commitment {
            let value = text
                .get(prefix.len()..)?
                .trim()
                .trim_end_matches(['.', '!']);
            if value.is_empty() {
                return Some("Which option should I record?".into());
            }
            req.action = "commit".into();
            req.patch = Some(Patch {
                commitment: Some(value.into()),
                ..Default::default()
            });
        } else {
            req.action = "prioritize".into();
            req.patch = Some(Patch {
                priority: Some(text.into()),
                ..Default::default()
            });
        }
        return None;
    }
    let active = state
        .decisions
        .facts()
        .filter(|f| !f.withdrawn && current.sources.contains(&f.id))
        .collect::<Vec<_>>();
    if lower.starts_with("withdraw ") {
        let key = text["withdraw ".len()..].trim();
        if !key.contains(char::is_whitespace) {
            // IDs are case sensitive and a final dot may be part of one.
            let unpunctuated = key.strip_suffix(['.', '!']).unwrap_or(key);
            let matching = active
                .iter()
                .filter(|f| f.id == key || f.id == unpunctuated)
                .collect::<Vec<_>>();
            let [f] = matching.as_slice() else {
                return Some(
                    "Which source should I withdraw? Use its exact ID or select it under Sources."
                        .into(),
                );
            };
            req.action = "withdraw".into();
            req.patch = Some(Patch {
                withdraw: vec![f.id.clone()],
                ..Default::default()
            });
            return None;
        }
    }
    if matches!(
        line,
        "that measurement was invalid"
            | "withdraw that measurement"
            | "that measurement is invalid"
    ) {
        let observed = active
            .iter()
            .filter(|f| {
                f.kind == Kind::Observed
                    || matches!(
                        f.quality.as_str(),
                        "first_crossing" | "above_through" | "point" | "sample"
                    )
            })
            .collect::<Vec<_>>();
        if let [f] = observed.as_slice() {
            req.action = "withdraw".into();
            req.patch = Some(Patch {
                withdraw: vec![f.id.clone()],
                ..Default::default()
            });
            return None;
        }
        return Some("Which measurement should I withdraw?".into());
    }
    // Resolve only a single, explicit scalar bound in its existing unit.
    // Keep the full language model for conversions, multiple changes, ranges,
    // statistical quantities and new evidence.
    let mut words = line
        .trim_end_matches('?')
        .split_whitespace()
        .collect::<Vec<_>>();
    let unit = words.pop()?;
    let raw = words.pop()?;
    let value = raw.parse::<f64>().ok().filter(|n| n.is_finite())?;
    let prefix = words.join(" ");
    let raw_words: Vec<_> = text.split_whitespace().collect();
    let named_key = match words.as_slice() {
        [_, verb] if matches!(*verb, "is" | "=") => Some(raw_words[0]),
        ["the", _, verb] if matches!(*verb, "is" | "=") => Some(raw_words[1]),
        ["what", "if", _, verb] if matches!(*verb, "is" | "=") => Some(raw_words[2]),
        _ => None,
    };
    let named = active
        .iter()
        .filter(|f| Some(f.id.as_str()) == named_key)
        .copied()
        .collect::<Vec<_>>();
    if named.is_empty()
        && named_key.is_some_and(|key| active.iter().any(|f| f.id.eq_ignore_ascii_case(key)))
    {
        return Some(
            "Which source should I update? Use its exact ID or select it under Sources.".into(),
        );
    }
    let candidate = if let [f] = named.as_slice() {
        *f
    } else if matches!(
        prefix.as_str(),
        "the actual limit is"
            | "the actual cap is"
            | "the limit is"
            | "the cap is"
            | "what if we had"
            | "what if the limit was"
            | "what if the cap was"
            | "what if the limit were"
            | "what if we have"
    ) {
        let choices = active
            .iter()
            .filter(|f| {
                f.quality == "hard_bound" && f.unit.to_lowercase() == unit && f.upper.is_none()
            })
            .collect::<Vec<_>>();
        match choices.as_slice() {
            [f] => **f,
            [] => return None,
            _ => return Some(format!("Which {unit} limit do you mean?")),
        }
    } else {
        return None;
    };
    if !what_if && line.ends_with('?') {
        return Some(format!(
            "Is this a correction to {}, or a hypothetical?",
            candidate.id
        ));
    }
    // Unit spelling is significant, e.g. MB and Mb. An unrepresentable
    // number must never become a slightly different saved measurement.
    if text
        .trim_end_matches(['.', '!', '?'])
        .split_whitespace()
        .next_back()
        != Some(candidate.unit.as_str())
    {
        return Some(format!("Please confirm the value in {}.", candidate.unit));
    }
    if !crate::decision_provider::exact_scalar(raw, value) {
        return Some("I cannot store that number at its original precision. Can you express it in smaller units?".into());
    }
    if candidate.unit.to_lowercase() != unit
        || candidate.upper.is_some()
        || !matches!(candidate.quality.as_str(), "exact" | "hard_bound")
        || !matches!(candidate.kind, Kind::Supplied | Kind::Observed)
    {
        return None;
    }
    let update = Fact {
        value: Some(value),
        text: text.into(),
        quote: text.into(),
        kind: Kind::Supplied,
        source: if what_if {
            "Owner proposal"
        } else {
            "Owner correction"
        }
        .into(),
        revision: 0,
        ..candidate.clone()
    };
    req.action = if what_if { "preview" } else { "correct" }.into();
    req.patch = Some(Patch {
        facts: vec![update],
        ..Default::default()
    });
    None
}
