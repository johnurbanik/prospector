//! A deliberately closed grammar for one additive resource requirement.
//! Consume the entire question or leave it for clarification. A number by
//! itself never implies a cost, conversion, or comparison direction.
use crate::decision_provider::exact_scalar;
use prospector_core::{
    calculation::{Expr, Op, Rule, Status, compute},
    decisions::{Check, Contingency, Fact, Kind, Patch},
};

#[derive(Clone, Copy)]
struct Words<'a>(&'a [&'a str]);

impl<'a> Words<'a> {
    fn pop(&mut self) -> Option<&'a str> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }

    fn eat(&mut self, phrases: &[&str]) -> bool {
        phrases.iter().any(|phrase| {
            let mut trial = *self;
            if phrase
                .split_whitespace()
                .all(|w| trial.pop().is_some_and(|s| s.eq_ignore_ascii_case(w)))
            {
                *self = trial;
                true
            } else {
                false
            }
        })
    }

    fn amount(&mut self) -> Option<(f64, &'a str)> {
        let raw = self.pop()?;
        if let Some(dollars) = raw.strip_prefix('$') {
            return Some((scalar(dollars)?, "$"));
        }
        let value = scalar(raw)?;
        let unit = self.pop()?;
        matches!(
            unit,
            "B" | "byte"
                | "bytes"
                | "KiB"
                | "MiB"
                | "GiB"
                | "MB"
                | "GB"
                | "ns"
                | "us"
                | "µs"
                | "ms"
                | "s"
                | "sec"
                | "second"
                | "seconds"
                | "min"
                | "minute"
                | "minutes"
                | "h"
                | "hour"
                | "hours"
                | "day"
                | "days"
                | "USD"
                | "EUR"
                | "GBP"
                | "credits"
                | "units"
                | "kg"
                | "g"
                | "W"
                | "mW"
        )
        .then_some((value, unit))
    }

    fn limit(&mut self) -> Option<(f64, &'a str)> {
        self.eat(&["the", "a", "our", "my"]);
        let labels = ["budget", "cap", "limit", "capacity", "ceiling"];
        if self.eat(&labels) {
            self.eat(&["is", "of", "=", ":"]);
            self.amount()
        } else {
            let amount = self.amount()?;
            self.eat(&labels).then_some(amount)
        }
    }

    fn term(&mut self, index: usize, facts: &mut Vec<Fact>, text: &str) -> Option<Expr> {
        let mut trial = *self;
        let count = trial.pop()?;
        let noun = trial.pop()?.to_ascii_lowercase();
        if matches!(
            noun.as_str(),
            "files"
                | "records"
                | "frames"
                | "buffers"
                | "blocks"
                | "pages"
                | "chunks"
                | "copies"
                | "images"
                | "samples"
                | "events"
                | "requests"
                | "items"
                | "seats"
                | "tickets"
                | "licenses"
                | "workers"
                | "servers"
                | "jobs"
                | "tasks"
                | "boxes"
                | "packs"
                | "batches"
                | "units"
                | "nodes"
                | "shards"
        ) && (noun != "units"
            || trial.0.first().is_some_and(|s| {
                ["at", "@", "of", "cost", "take", "use"]
                    .iter()
                    .any(|w| s.eq_ignore_ascii_case(w))
            }))
            && count.bytes().all(|c| c.is_ascii_digit())
        {
            let quantity = scalar(count)?;
            let explicit_rate = trial.eat(&["at", "@", "of"]);
            if !explicit_rate {
                trial.eat(&["cost", "take", "use"]);
            }
            let (value, unit) = trial.amount()?;
            if !trial.eat(&["each", "apiece"]) && !explicit_rate {
                return None;
            }
            *self = trial;
            let q = fact(facts, text, format!("quantity{index}"), quantity, &noun);
            let rate = fact(
                facts,
                text,
                format!("rate{index}"),
                value,
                &format!("{unit}/{noun}"),
            );
            return Some(Expr::Mul(vec![q, rate]));
        }
        self.eat(&["a fixed", "a", "fixed"]);
        let labels = [
            "reserve", "overhead", "setup", "fee", "shipping", "metadata", "padding",
        ];
        let named = self.eat(&labels);
        if named {
            self.eat(&["of", "is", "=", ":"]);
        }
        let (value, unit) = self.amount()?;
        if !named {
            let mut suffix = *self;
            suffix.eat(&["of", "for", "fixed"]);
            if suffix.eat(&labels) {
                *self = suffix;
            }
        }
        Some(fact(facts, text, format!("amount{index}"), value, unit))
    }
}

fn scalar(raw: &str) -> Option<f64> {
    if !raw.starts_with(|c: char| c.is_ascii_digit())
        || !raw.ends_with(|c: char| c.is_ascii_digit())
        || !raw.bytes().all(|c| c.is_ascii_digit() || c == b'.')
    {
        return None;
    }
    let n = raw.parse::<f64>().ok()?;
    (n.is_finite() && exact_scalar(raw, n)).then_some(n)
}

fn fact(facts: &mut Vec<Fact>, text: &str, id: String, value: f64, unit: &str) -> Expr {
    facts.push(Fact {
        text: format!("{id} = {value} {unit}"),
        kind: Kind::Supplied,
        quote: text.into(),
        source: "Owner message".into(),
        quality: if id == "limit" { "hard_bound" } else { "exact" }.into(),
        id: id.clone(),
        unit: unit.into(),
        value: Some(value),
        ..Fact::default()
    });
    Expr::Fact(id)
}

pub(super) fn infer(text: &str) -> Option<Patch> {
    let text = text.trim();
    if text.len() > 4096 {
        return None;
    }
    let tokens = text
        .trim_end_matches('?')
        .split_whitespace()
        .map(|s| s.strip_suffix([',', '.', ';', ':']).unwrap_or(s))
        .collect::<Vec<_>>();
    let mut words = Words(&tokens);
    words.eat(&["given", "with"]);
    let mut trial = words;
    let first = trial.limit();
    if first.is_some() {
        words = trial;
    }
    words.eat(&[
        "can we afford",
        "can we fit",
        "can i afford",
        "can i fit",
        "we need",
        "i need",
        "we have",
        "we use",
        "we require",
        "we pay",
        "can",
        "will",
        "does",
        "do",
    ]);
    let mut facts = Vec::new();
    let mut terms = Vec::new();
    loop {
        if terms.len() >= 16 {
            return None;
        }
        terms.push(words.term(terms.len() + 1, &mut facts, text)?);
        if !words.eat(&["plus", "+", "and"]) {
            break;
        }
    }
    let (op, (value, unit)) = if let Some(limit) = first {
        words.eat(&["fit"]);
        (Op::Le, limit)
    } else {
        words.eat(&["fit", "fits", "stay"]);
        let strict = words.eat(&["under", "<"]);
        if strict || words.eat(&["within", "inside", "in", "into", "<=", "≤"]) {
            let mut trial = words;
            let limit = if let Some(limit) = trial.limit() {
                words = trial;
                limit
            } else {
                words.amount()?
            };
            (if strict { Op::Lt } else { Op::Le }, limit)
        } else {
            words.eat(&["with", "against"]);
            (Op::Le, words.limit()?)
        }
    };
    if !words.0.is_empty() {
        return None;
    }
    let right = fact(&mut facts, text, "limit".into(), value, unit);
    let left = if terms.len() == 1 {
        terms.pop()?
    } else {
        Expr::Add(terms)
    };
    let rule = Rule::Compare { left, op, right };
    let inputs = facts
        .iter()
        .map(|f| Some((f.id.clone(), f.input()?)))
        .collect::<Option<_>>()?;
    if !matches!(compute(&rule, &inputs).status, Status::Met | Status::Failed) {
        return None;
    }
    let branch = |status, recommendation: &str, next_test: &str| Contingency {
        when: [("fits".into(), status)].into(),
        recommendation: recommendation.into(),
        next_test: next_test.into(),
    };
    Some(Patch {
        objective: Some(text.into()),
        scope: Some("Only the listed quantities and costs count toward this limit.".into()),
        facts,
        checks: Some(vec![Check {
            id: "fits".into(),
            label: "Does the listed total fit the limit?".into(),
            rule,
        }]),
        contingencies: Some(vec![
            branch(
                Status::Met,
                "The listed total fits. Keep this option open.",
                "Check for omitted costs before committing.",
            ),
            branch(
                Status::Failed,
                "The listed total does not fit. Revise the plan.",
                "Reduce a cost or confirm a higher limit and check again.",
            ),
        ]),
        ..Patch::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn all_costs_are_grounded_and_replayable() {
        let question = "Can 3 files at 8 MiB each plus a 2 MiB reserve fit in a 24 MiB budget?";
        let patch = infer(question).unwrap();
        let rule = &patch.checks.as_ref().unwrap()[0].rule;
        let mut inputs = patch
            .facts
            .iter()
            .map(|f| {
                f.validate().unwrap();
                assert_eq!(f.quote, question);
                (f.id.clone(), f.input().unwrap())
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            rule.references(),
            ["amount2", "limit", "quantity1", "rate1"]
        );
        assert_eq!(inputs["rate1"].unit, "MiB/files");
        assert_eq!(compute(rule, &inputs).status, Status::Failed);
        inputs.get_mut("quantity1").unwrap().value = 2.;
        assert_eq!(compute(rule, &inputs).status, Status::Met);
        inputs.remove("amount2");
        assert_eq!(compute(rule, &inputs).status, Status::Unresolved);
        let branches = patch.contingencies.unwrap();
        prospector_core::decisions::validate_contingencies(&branches, ["fits"]).unwrap();
        assert_eq!(branches.len(), 2);
    }

    #[test]
    fn accepts_only_compatible_totals_and_respects_strict_limits() {
        for (question, expected) in [
            (
                "Can we afford 4 seats at $30 each plus a $10 fee with a $125 budget?",
                Status::Failed,
            ),
            (
                "We need 18 hours plus 4 hours of setup. The limit is 20 hours.",
                Status::Failed,
            ),
            (
                "Budget: 2 hours. Will 90 minutes plus 30 minutes fit?",
                Status::Met,
            ),
            ("Will 2 MiB stay under 2048 KiB?", Status::Failed),
            (
                "Can 2 jobs at 30 minutes each plus 3 tasks at 10 minutes each fit within 90 minutes?",
                Status::Met,
            ),
            ("We need 4 units. Capacity is 5 units.", Status::Met),
        ] {
            let patch = infer(question).unwrap_or_else(|| panic!("{question}"));
            let inputs = patch
                .facts
                .iter()
                .map(|f| (f.id.clone(), f.input().unwrap()))
                .collect();
            let rule = &patch.checks.unwrap()[0].rule;
            assert_eq!(compute(rule, &inputs).status, expected, "{question}");
        }
    }

    #[test]
    fn rejects_partial_or_uncertain_readings() {
        for text in [
            "What if we need 3 hours? Limit is 5 hours.",
            "We need about 6 MiB. Cap is 7 MiB.",
            "We need 3 hours or 4 hours. Limit 8 hours.",
            "We need 3 hours and 20 MiB. Limit 8 hours.",
            "Can we afford 4 seats at $30 each plus tax with a $125 budget?",
            "We need 10 MB. Limit 11 MiB.",
            "Can 3 files at 8 MiB per second fit in 24 MiB?",
            "Can 3 files at 8 MiB each fit in 24 MiB, plus reserve?",
            "Can 3 files at 8 MiB each fit in 24 MiB? Deadline 5 days.",
            "Can 3 files at 8 MiB each fit in 24 MiB or 32 MiB?",
            "We need 9007199254740993 bytes. Cap 1 GiB.",
            "Can 3 files at 8 MiB each plus 2 MiB fit?",
            "We need 3 hours. 5 hours.",
            "3 hours and 5 hours",
        ] {
            assert!(infer(text).is_none(), "{text}");
        }
    }
}
