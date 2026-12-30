//! Read a labelled matrix when the prose also states the accounting rules.
//! Treat every cost, exclusion and condition as binding. Unrecognized input
//! falls back to the conversation, without certifying a partial matrix.
use prospector_core::menu::{self, MenuCondition, MenuEvidence, MenuGroup, MenuSpec, MenuStatus};
use std::collections::BTreeMap;

fn any(text: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| text.contains(p))
}

fn has_word(text: &str, words: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|s| words.split_whitespace().any(|w| w == s))
}

fn integer(s: &str) -> Option<u64> {
    s.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    s.parse().ok()
}

fn tuple(s: &str) -> Option<Vec<u64>> {
    s.split('/').map(integer).collect()
}

// Row headings are optional. After the heading consume every token as a
// pair. One datum missing in the last option declines the whole table.
fn row(line: &str) -> Option<MenuGroup> {
    let mut group = BTreeMap::new();
    for (i, entry) in line.trim_end_matches('.').split(',').enumerate() {
        let mut words = entry.split_whitespace().rev();
        let amounts = tuple(words.next()?)?;
        let id = words.next()?;
        let prefix = words.collect::<Vec<_>>();
        if !id.starts_with(char::is_alphabetic)
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || prefix.len() > 3
            || prefix.iter().any(|w| {
                i != 0
                    || !w
                        .trim_end_matches(':')
                        .chars()
                        .all(|c| c.is_alphabetic() || c == '-')
            })
            || has_word(
                &prefix.join(" ").to_ascii_lowercase(),
                "must require lock locked excluded fixed except only use choose keep extra",
            )
            || group.insert(id.to_owned(), amounts).is_some()
        {
            return None;
        }
    }
    (group.len() >= 2).then_some(MenuGroup(group))
}

// Require one occurrence of each one-off declaration. In particular a
// second ceiling cannot supersede the first ceiling by accident.
fn take<'a>(clauses: &mut Vec<&'a str>, test: impl Fn(&str) -> bool) -> Option<&'a str> {
    let mut found = None;
    for (i, line) in clauses.iter().enumerate() {
        if test(&line.to_ascii_lowercase()) && found.replace(i).is_some() {
            return None;
        }
    }
    Some(clauses.remove(found?))
}

fn labelled(list: &str) -> Option<(Vec<u64>, Vec<String>)> {
    let mut values = Vec::new();
    let mut units = Vec::new();
    for entry in list.split(',').flat_map(|s| s.split(" and ")) {
        let mut words = entry.split_whitespace();
        let (value, unit) = match (words.next()?, words.next()?) {
            ("half", "a") => match words.next()? {
                "millisecond" => (500, "us"),
                "second" => (500, "ms"),
                _ => return None,
            },
            (n, u) => (integer(n)?, u),
        };
        if words.next().is_some() || !unit.chars().all(char::is_alphabetic) {
            return None;
        }
        values.push(value);
        units.push(unit.to_owned());
    }
    Some((values, units))
}

fn ceilings(clause: &str) -> Option<(Vec<u64>, Vec<String>)> {
    let s = clause
        .strip_suffix(", inclusive")
        .or_else(|| clause.strip_suffix(", equality allowed"))
        .unwrap_or(clause);
    let start = s
        .find(|c: char| c.is_ascii_digit())
        .into_iter()
        .chain(s.find("half "))
        .min()?;
    let prefix = s[..start].trim_end_matches([' ', ':']).to_ascii_lowercase();
    let key = prefix
        .strip_prefix("the ")
        .or_else(|| prefix.strip_prefix("my "))
        .or_else(|| prefix.strip_prefix("our "))
        .unwrap_or(&prefix);
    let key = key.strip_suffix(" are").unwrap_or(key);
    if !matches!(
        key,
        "caps" | "ceilings" | "limits" | "no more than" | "we have no more than" | "budgets"
    ) {
        return None;
    }
    labelled(&s[start..])
}

// Named columns are matched in their original order including case. For
// example "kg of freight" also permits "the freight ceiling" as a target.
fn columns(header: &str, units: &[String], target: &str) -> Option<String> {
    let names = header
        .strip_suffix(" respectively")
        .or_else(|| header.strip_suffix(", in that order"))
        .unwrap_or(header);
    let (name, names) = names
        .split_once(" are ")
        .or_else(|| names.split_once(':'))?;
    if let Some(width) = name
        .strip_prefix("The ")
        .and_then(|s| s.split_once(" numbers"))
        .and_then(|(n, _)| count(n))
        && width != units.len()
    {
        return None;
    }
    let fields = names
        .split(',')
        .flat_map(|s| s.split(" and "))
        .map(str::trim)
        .collect::<Vec<_>>();
    if fields.len() != units.len()
        || names.chars().any(char::is_numeric)
        || has_word(
            &header.to_ascii_lowercase(),
            "except only require lock extra if or without",
        )
    {
        return None;
    }
    let mut result = None;
    for (field, unit) in fields.into_iter().zip(units) {
        let matches = |u: &str| field.split_whitespace().any(|word| word == u);
        if !matches(unit) || units.iter().filter(|u| matches(u)).count() != 1 {
            return None;
        }
        if (unit == target
            || field
                .split_once(" of ")
                .is_some_and(|(_, name)| name == target))
            && result.replace(unit.clone()).is_some()
        {
            return None;
        }
    }
    result
}

fn negotiable(clause: &str) -> Option<&str> {
    let lower = clause.to_ascii_lowercase();
    let prefix = [
        "only ",
        "i can negotiate only ",
        "i can only negotiate ",
        "we can negotiate only ",
        "we can only negotiate ",
    ]
    .into_iter()
    .find(|p| lower.starts_with(*p))?;
    let rest = &clause[prefix.len()..];
    let rest = rest.strip_prefix("the ").unwrap_or(rest);
    for suffix in [
        " can change",
        " can increase",
        " may increase",
        " is negotiable",
        " can be raised",
    ] {
        if let Some(name) = rest.strip_suffix(suffix) {
            return Some(name.strip_suffix(" ceiling").unwrap_or(name));
        }
    }
    prefix
        .contains("negotiate")
        .then(|| rest.strip_suffix(" ceiling").unwrap_or(rest))
}

// A declared count is useful protection against silently dropping a stage.
fn count(s: &str) -> Option<usize> {
    let words = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen",
    ];
    words
        .iter()
        .position(|w| *w == s)
        .or_else(|| s.parse().ok())
}

fn cardinality(line: &str, groups: usize) -> bool {
    let words = line.split_whitespace().collect::<Vec<_>>();
    if any(
        line,
        &[
            "one choice per ",
            "one per ",
            "one option per ",
            "one from each ",
        ],
    ) {
        return matches!(
            words.last().copied(),
            Some("row" | "line" | "group" | "stage")
        ) && !words.windows(2).any(|w| {
            matches!(
                w[1].trim_end_matches(','),
                "stages" | "groups" | "rows" | "lines"
            ) && count(w[0]).is_some_and(|n| n != groups)
        });
    }
    (line.starts_with("pick ") || line.starts_with("select ") || line.contains(" with one "))
        && words.iter().filter(|w| **w == "one").count() == groups
}

fn fixed(s: &str, spec: &MenuSpec) -> Option<Vec<u64>> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let (prefix, data) = s.split_at(start);
    let meaning = prefix.to_ascii_lowercase();
    // Finding the first digit must not discard a sign, a currency prefix
    // or a qualifier such as "around". Consume the introductory words too.
    if !matches!(
        meaning.split_whitespace().next_back(),
        Some("of" | "at" | "is" | "are")
    ) && !meaning.trim_end().ends_with(':')
    {
        return None;
    }
    if !any(
        &meaning,
        &["fixed", "setup", "overhead", "single", "one-time"],
    ) || has_word(
        &meaning,
        "per each except unless only instead variable another extra or if",
    ) || !(meaning.contains("fixed")
        || has_word(&meaning, "once single")
        || meaning.contains("one-time"))
    {
        return None;
    }
    if data.contains('/') {
        let (costs, tail) = data.split_once(' ').unwrap_or((data, ""));
        if !tail.is_empty() {
            let tail = tail.strip_prefix("in those units").unwrap_or(tail).trim();
            if !tail.is_empty() {
                let n = tail.strip_prefix("and add all ")?.strip_suffix(" tuples")?;
                if count(n)? != spec.groups.len() {
                    return None;
                }
            }
        }
        return tuple(costs);
    }
    let (values, units) = labelled(data)?;
    if units.len() != spec.units.len()
        || units
            .iter()
            .zip(&spec.units)
            .zip(&values)
            .any(|((a, b), n)| a != b && !(*n == 1 && b.strip_suffix('s') == Some(a.as_str())))
    {
        return None;
    }
    Some(values)
}

fn rule_ids<'a>(s: &'a str, spec: &MenuSpec) -> Option<Vec<&'a str>> {
    let mut ids = Vec::new();
    for word in s.split_whitespace().map(|w| w.trim_matches([',', ':'])) {
        if spec.groups.iter().any(|g| g.0.contains_key(word)) {
            ids.push(word);
        } else if word.chars().any(char::is_numeric)
            || spec
                .groups
                .iter()
                .any(|g| g.0.keys().any(|k| k.eq_ignore_ascii_case(word)))
        {
            return None;
        }
    }
    Some(ids)
}

fn exclusions(s: &str) -> Option<Vec<[String; 2]>> {
    let mut pairs = Vec::new();
    let list = [
        "The forbidden pairs are ",
        "Forbidden pairs: ",
        "Banned pairs: ",
        "No ",
    ]
    .iter()
    .find_map(|p| s.strip_prefix(*p));
    for pair in list.unwrap_or(s).split(',') {
        let pair = pair.trim();
        let pair = pair
            .strip_prefix("and ")
            .or_else(|| pair.strip_prefix("or "))
            .unwrap_or(pair);
        let connectors = if list.is_some() {
            &[" with ", " + "][..]
        } else {
            &[
                " rules out ",
                " cannot use ",
                " is forbidden with ",
                " excludes ",
                " conflicts with ",
            ][..]
        };
        let (a, b) = connectors.iter().find_map(|c| pair.split_once(*c))?;
        pairs.push([a.to_owned(), b.to_owned()]);
    }
    Some(pairs)
}

fn condition(s: &str, ids: &[&str], spec: &MenuSpec) -> Option<MenuCondition> {
    if let [id] = ids
        && s.contains(&format!("whether to require {id} "))
        && s.contains(" or allow any ")
        && !has_word(s, "voted if unless already settled and")
    {
        return Some(MenuCondition::Choice {
            require: (*id).to_owned(),
        });
    }
    let (prefix, charge) = s.split_once("nonnegative ")?;
    let (base, trigger) = prefix.split_once(" except ")?;
    let (subject, verb) = trigger.split_once(ids.join(" and ").as_str())?;
    if !base.ends_with(" are exact")
        || ids.is_empty()
        || !any(verb, &["unknown", "unmeasured", " adds "])
        || has_word(subject, "and or not excluding without per except")
        || has_word(verb, "and or not per if unless each")
        || !any(verb, &[" extra", " adds "])
        || has_word(charge, "or and per each twice at least most except if")
    {
        return None;
    }
    let mut units = spec
        .units
        .iter()
        .filter(|u| charge.split_whitespace().any(|w| w == *u));
    let unit = units.next()?.clone();
    if units.next().is_some() {
        return None;
    }
    Some(MenuCondition::Extra {
        unit,
        when: ids.iter().map(|s| (*s).to_owned()).collect(),
    })
}

fn declaration(s: &str) -> bool {
    if let Some((subject, claim)) = s.split_once(" are ")
        && matches!(
            subject.split_whitespace().last(),
            Some("costs" | "values" | "figures" | "tuples" | "prices")
        )
    {
        return matches!(
            claim,
            "exact"
                | "additive"
                | "exact and complete"
                | "exact with no further interactions"
                | "exact and additive"
                | "exact, additive and complete"
                | "exact additive costs"
        );
    }
    let line = s.strip_prefix("there are ").unwrap_or(s);
    if let Some(items) = line.strip_prefix("no other ") {
        return matches!(
            items,
            "interactions" | "costs" | "pairs are prohibited" | "costs or conflicts" | "conflicts"
        );
    }
    if s.ends_with("add across selections") || s == "costs add" {
        return true;
    }
    // Limited contextual framing and the request itself. Anything
    // carrying a number, unit, option or extra restriction is rejected.
    if has_word(
        s,
        "except without must require instead plus or extra per lock unless forbid budget fixed excluding incompatible cannot cap change tax delay charge additional should shall always obligatory mandatory",
    ) || any(s, &["at most", "need to", "never use"])
    {
        return false;
    }
    s.starts_with("i'm ")
        || s.starts_with("this is ")
        || s.ends_with("been specified")
        || s.starts_with("what ")
        || s.starts_with("give ")
        || s.starts_with("find ")
}

fn rules(clauses: Vec<&str>, spec: &mut MenuSpec) -> Option<()> {
    let mut per_group = false;
    let mut empty_pairs = false;
    for s in clauses {
        let lower = s.to_ascii_lowercase();
        let l = lower.as_str();
        if matches!(
            l,
            "no forbidden pairs" | "no exclusions" | "no conflicts" | "no pairs are prohibited"
        ) {
            empty_pairs = true;
            continue;
        }
        if cardinality(l, spec.groups.len()) {
            if per_group
                || has_word(
                    l,
                    "except or if unless require keep lock fixed extra prohibit exclude only",
                )
                || spec.groups.iter().any(|g| {
                    g.0.keys()
                        .any(|id| s.split_whitespace().any(|w| w.trim_matches(',') == id))
                })
                || any(l, &[" with two ", "must use"])
            {
                return None;
            }
            per_group = true;
            continue;
        }
        let ids = rule_ids(s, spec)?;
        if !ids.is_empty() {
            if l.contains("whether") || l.contains("nonnegative") {
                let value = condition(s, &ids, spec)?;
                if spec.condition.replace(value).is_some() {
                    return None;
                }
            } else if let [id] = ids.as_slice()
                && (s.ends_with(&format!("voted to require {id}"))
                    || s.ends_with(&format!("must use {id}"))
                    || s == format!("Require {id}"))
                && !any(
                    l,
                    &[" if ", " or ", " might ", " maybe ", "unless ", "whether "],
                )
            {
                spec.locked.push((*id).to_owned());
            } else {
                spec.banned.extend(exclusions(s)?)
            }
            continue;
        }
        if spec
            .units
            .iter()
            .any(|unit| s.split_whitespace().any(|w| w == unit))
        {
            return None;
        }
        // A follow-on statement about binding policy or pending measurement
        // must agree with an actual declared lock or open model branch.
        let consistent = if l.ends_with("is binding") {
            !spec.locked.is_empty() && !matches!(spec.condition, Some(MenuCondition::Choice { .. }))
        } else if l.starts_with("there is no agreed ") || l.ends_with("can decide") {
            matches!(spec.condition, Some(MenuCondition::Choice { .. }))
        } else if l.ends_with("been timed") {
            matches!(spec.condition, Some(MenuCondition::Extra { .. }))
        } else {
            declaration(l)
        };
        if !consistent {
            return None;
        }
    }
    (per_group && (empty_pairs == spec.banned.is_empty())).then_some(())
}

pub(super) fn extract(text: &str) -> Option<MenuSpec> {
    if text.len() > 16 * 1024 || !text.contains('/') {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains(['<', '>', '~', '%', '±'])
        || has_word(
            &lower,
            "uncertain sampled inexact not nonadditive instead exclusive strictly incomplete discount twice weighted unless",
        )
        || any(
            &lower,
            &[
                "approx",
                "estimate",
                "p99",
                "percentile",
                "non-additive",
                "at least",
                "maximum of",
                "subject to",
                "no longer",
            ],
        )
    {
        return None;
    }
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>();
    if lines.len() > 16 || lines.iter().any(|l| l.len() > 1024) {
        return None;
    }
    let mut groups = Vec::new();
    let mut clauses = Vec::new();
    for &line in &lines {
        if line.split_whitespace().filter(|w| w.contains('/')).count() >= 2 {
            groups.push(row(line)?)
        } else {
            clauses.extend(
                line.split(['.', '?', '!', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            );
        }
    }
    if groups.len() < 2
        || !any(&lower, &["exact ", "exact.", "exact,"])
        || !any(
            &lower,
            &[
                "add across",
                "add all ",
                "add the entries",
                "additive",
                "costs add",
            ],
        )
        || !any(
            &lower,
            &[
                "complete",
                "no further interactions",
                "no other interactions",
                "no other costs",
                "exact except",
            ],
        )
    {
        return None;
    }

    let (caps, units) = ceilings(take(&mut clauses, |s| {
        has_word(s, "limits ceilings caps budgets") || s.contains("no more than ")
    })?)?;
    let target = negotiable(take(&mut clauses, |s| negotiable(s).is_some())?)?;
    let header = take(&mut clauses, |s| {
        has_word(s, "figures tuples numbers columns units")
            && (s.contains(" are ") || s.contains(':'))
            && !s.contains("except")
    })?;
    let target = columns(header, &units, target)?;
    let mut spec = MenuSpec {
        status: MenuStatus::Model,
        evidence: MenuEvidence::ExactAdditive,
        units,
        caps,
        fixed: vec![],
        target,
        groups,
        banned: vec![],
        locked: vec![],
        condition: None,
        support: lines.into_iter().map(str::to_owned).collect(),
    };
    spec.fixed = fixed(
        take(&mut clauses, |s| {
            any(s, &["overhead", "setup", "fixed", "fee of"])
        })?,
        &spec,
    )?;
    rules(clauses, &mut spec)?;
    menu::compare(&spec).ok()?;
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const OPENINGS: &str = include_str!("../../../../benchmarks/grill_me_eval/v3/openings.json");
    const REFERENCE: &str = include_str!("../../../../benchmarks/grill_me_eval/v3/menus.json");

    #[test]
    fn reconstructs_complete_models_from_the_original_briefs() {
        let prompts: Value = serde_json::from_str(OPENINGS).unwrap();
        let catalog: Value = serde_json::from_str(REFERENCE).unwrap();
        for (name, condition) in [
            ("dome-certain", Value::Null),
            (
                "dome-open",
                json!({"type":"extra","unit":"us","when":["G4"]}),
            ),
            ("ring-certain", Value::Null),
            ("ring-open", json!({"type":"choice","require":"S2"})),
            ("tent-certain", Value::Null),
            (
                "tent-open",
                json!({"type":"extra","unit":"hours","when":["B1","M3"]}),
            ),
            (
                "tent-irrelevant",
                json!({"type":"extra","unit":"hours","when":["B2"]}),
            ),
        ] {
            let brief = prompts[name].as_str().unwrap();
            let spec = extract(brief).unwrap_or_else(|| panic!("missed {name}"));
            let mut expected = catalog[name.split_once('-').unwrap().0].clone();
            if condition["type"] == "choice" {
                expected["locked"] = json!([])
            }
            expected["condition"] = condition;
            expected["status"] = json!("model");
            expected["evidence"] = json!("exact_additive");
            expected["support"] = json!(
                brief
                    .lines()
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>()
            );
            assert_eq!(serde_json::to_value(spec).unwrap(), expected, "{name}");
        }
        assert!(extract(prompts["dome-unsupported"].as_str().unwrap()).is_none());
    }

    const EXAMPLE:&str="Choose one option per row. Units: kg, days and USD. Costs are exact, additive and complete. Fixed costs: 1/2/0. Caps: 10 kg, 8 days and 55 USD. Only USD may increase.
Motors MX 3/2/34, MY 4/3/32.
Chassis CT 5/3/26, CB 6/1/23.
CB conflicts with MY.";

    #[test]
    fn other_labels_column_order_and_target() {
        let spec = extract(EXAMPLE).unwrap();
        assert_eq!(spec.units, ["kg", "days", "USD"]);
        assert_eq!(spec.target, "USD");
        assert_eq!(spec.fixed, [1, 2, 0]);
        assert_eq!(spec.groups[1].0["CB"], [6, 1, 23]);
        assert_eq!(spec.banned[0], ["CB", "MY"]);
        assert_eq!(menu::compare(&spec).unwrap().examined, 4);
        let reversed = EXAMPLE
            .replace("CB conflicts with MY.", "No exclusions.")
            .replace("kg, days and USD", "days, USD and kg")
            .replace("10 kg, 8 days and 55 USD", "8 days, 55 USD and 10 kg")
            .replace("Only USD may increase", "Only kg may increase");
        let spec = extract(&reversed).unwrap();
        assert_eq!(spec.target, "kg");
        assert_eq!(spec.units, ["days", "USD", "kg"]);
        assert!(spec.banned.is_empty());
    }

    #[test]
    fn declines_ambiguous_incomplete_and_unsupported_models() {
        for (from, to) in [
            ("3/2/34", "3/2"),
            ("3/2/34", "3/2/"),
            ("3/2/34", "-3/2/34"),
            ("3/2/34", "3/2/34.5"),
            ("MY 4/3/32", "MX 4/3/32"),
            ("MX 3/2/34", "MX 3/2/34, Z"),
            ("kg, days and USD", "days, kg and USD"),
            ("10 kg, 8 days", "10 days, 8 kg"),
            ("55 USD", "55 EUR"),
            ("55 USD", ""),
            ("55 USD", "55 USD for the first month"),
            ("55 USD", "54-55 USD"),
            ("Fixed costs: 1/2/0.", ""),
            (
                "Fixed costs: 1/2/0.",
                "Fixed costs: 1/2/0. Plus a fee of 1 USD.",
            ),
            ("1/2/0", "1/2"),
            ("1/2/0", "-1/2/0"),
            ("1/2/0", "around 1/2/0"),
            ("1/2/0", "1/2/0 per option"),
            ("Only USD may increase", "Only USD and days may increase"),
            (
                "Only USD may increase",
                "Only USD may increase. Only days can change",
            ),
            ("one option per row", "any number of options"),
            ("exact", "almost exact"),
            ("exact", "estimates"),
            ("additive", "non-additive"),
            ("additive", "separate p99 values"),
            ("CB conflicts with MY.", ""),
            ("CB conflicts with MY.", "CB conflicts with Z1."),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. No exclusions.",
            ),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. This decision is binding.",
            ),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. There is no agreed rule yet.",
            ),
            ("Motors MX", "Must use MX"),
            ("CB conflicts with MY.", "CB conflicts with MX and MY."),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. Require MX unless CT is picked.",
            ),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. MX incurs a surcharge of unknown size.",
            ),
            (
                "CB conflicts with MY.",
                "CB conflicts with MY. One other interaction is unknown.",
            ),
        ] {
            assert_ne!(EXAMPLE.replace(from, to), EXAMPLE);
            assert!(
                extract(&EXAMPLE.replace(from, to)).is_none(),
                "accepted {from} => {to}"
            );
        }
    }

    #[test]
    fn no_silent_loss_of_extra_costs_or_owner_constraints() {
        let prompts: Value = serde_json::from_str(OPENINGS).unwrap();
        let brief = prompts["dome-open"].as_str().unwrap();
        for (from, to) in [
            ("nonnegative", "unknown"),
            ("in us", "in ms"),
            ("in us", "in us or mW"),
            ("with G4 has", "with G4 or V2 has"),
            ("with G4 has", "with G4 and Q9 has"),
            ("five stages", "six stages"),
            ("one-time overhead", "per-option overhead"),
            ("equality allowed", "equality forbidden"),
            ("half a millisecond", "half a minute"),
            ("in those units", "in reverse order"),
            ("G2 with A1", "G2 with an unknown part"),
        ] {
            assert_ne!(brief.replace(from, to), brief);
            assert!(
                extract(&brief.replace(from, to)).is_none(),
                "accepted {from} => {to}"
            );
        }
    }
}
