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

// Descriptions can name things, never change the arithmetic or scope.
fn label(s: &str) -> bool {
    (1..=3).contains(&s.split_whitespace().count())
        && s.split_whitespace().all(|word| {
            word.split('-')
                .all(|part| !part.is_empty() && part.chars().all(char::is_alphabetic))
        })
        && !has_word(
            s,
            "must require required requires lock locked exclude excluded excluding excludes forbid forbidden ban banning banned unavailable prohibited restricted out omit omitting excepting but not no refuse reject avoid skipping skip fixed except only use choose keep extra if or and unless without may some any most at up to per each all every one two zero plus minus less more double half max maximum minimum contingent",
        )
}

// Row headings are optional. After the heading consume every token as a
// pair. One datum missing in the last option declines the whole table.
fn row(line: &str) -> Option<(String, MenuGroup)> {
    let mut group = BTreeMap::new();
    let mut heading = String::new();
    for (i, entry) in line.trim_end_matches('.').split(',').enumerate() {
        let mut words = entry.split_whitespace().rev();
        let amounts = tuple(words.next()?)?;
        let id = words.next()?;
        let prefix = words.rev().collect::<Vec<_>>().join(" ");
        if !prefix.is_empty() {
            heading = prefix.trim_end_matches(':').to_ascii_lowercase();
            if i != 0 || !label(&heading) {
                return None;
            }
        }
        if !id.starts_with(char::is_alphabetic)
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            || group.insert(id.to_owned(), amounts).is_some()
        {
            return None;
        }
    }
    (group.len() >= 2).then_some((heading, MenuGroup(group)))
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

// Each fact must come from an affirmative statement about the entire
// matrix. A partial subject ("some costs") cannot establish any of them.
#[derive(Default)]
struct Accounting {
    exact: bool,
    additive: bool,
    complete: bool,
}

fn whole_table(subject: &str) -> bool {
    let (scope, noun) = subject.rsplit_once(' ').unwrap_or(("", subject));
    matches!(
        scope,
        "" | "the" | "all" | "these" | "all the" | "listed" | "the listed" | "all listed"
    ) && matches!(noun, "costs" | "values" | "figures" | "tuples" | "prices")
}

// Named columns are matched in their original order including case. For
// example "kg of freight" also permits "the freight ceiling" as a target.
fn columns(header: &str, units: &[String], target: &str, facts: &mut Accounting) -> Option<String> {
    let names = header
        .strip_suffix(" respectively")
        .or_else(|| header.strip_suffix(", in that order"))
        .unwrap_or(header);
    let (name, names) = names
        .split_once(" are ")
        .or_else(|| names.split_once(':'))?;
    let name = name.to_ascii_lowercase();
    let counted = name
        .strip_prefix("the ")
        .and_then(|n| n.strip_suffix(" numbers in each entry"))
        .and_then(count)
        == Some(units.len());
    let names = names.trim();
    let names = if whole_table(&name) || counted {
        if let Some(rest) = names.strip_prefix("exact ") {
            facts.exact = true;
            rest
        } else {
            names
        }
    } else if matches!(
        name.as_str(),
        "units" | "columns" | "the units" | "the columns"
    ) {
        names
    } else {
        return None;
    };
    let fields = names
        .split(',')
        .flat_map(|s| s.split(" and "))
        .map(str::trim)
        .collect::<Vec<_>>();
    if fields.len() != units.len() {
        return None;
    }
    let mut result = None;
    for (field, unit) in fields.into_iter().zip(units) {
        let matches = |u: &str| field.split_whitespace().any(|word| word == u);
        let plain = field == unit
            || field.strip_prefix(unit.as_str()).is_some_and(|s| {
                s.strip_prefix(" of ")
                    .or_else(|| s.strip_prefix(" per "))
                    .is_some_and(|name| label(&name.to_ascii_lowercase()))
            })
            || field.rsplit_once(' ').is_some_and(|(name, u)| {
                u == unit && !name.contains(' ') && label(&name.to_ascii_lowercase())
            });
        if !plain || units.iter().filter(|u| matches(u)).count() != 1 {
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

// Consume the complete instruction. Searching for "one option per row"
// also matches "at most one option per row", a different search space.
fn cardinality(line: &str, headings: &[String]) -> bool {
    let command = ["pick ", "select ", "choose ", "take "]
        .iter()
        .find_map(|prefix| line.strip_prefix(*prefix));
    let instruction = if let Some((subject, rest)) = line.split_once(" must fill each of ") {
        let Some((quantity, instruction)) = rest.split_once(", ") else {
            return false;
        };
        let Some((n, rows)) = quantity.split_once(' ') else {
            return false;
        };
        if !subject.strip_prefix("the ").is_some_and(label)
            || count(n) != Some(headings.len())
            || !matches!(rows, "rows" | "groups" | "lines" | "stages")
        {
            return false;
        }
        instruction
    } else {
        command.unwrap_or(line)
    };
    let instruction = instruction.strip_prefix("exactly ").unwrap_or(instruction);
    if let Some((what, group)) = instruction
        .split_once(" per ")
        .or_else(|| instruction.split_once(" from each "))
    {
        return matches!(what, "one" | "one option" | "one choice")
            && matches!(group, "row" | "line" | "group" | "stage");
    }

    // An enumerated request must name each row once. Permit a singular
    // noun, a hyphenated heading and a short descriptor after the name.
    let list = if let Some(list) = command {
        list
    } else if let Some((task, list)) = line
        .strip_prefix("i have to ")
        .or_else(|| line.strip_prefix("we have to "))
        .and_then(|s| s.split_once(" with "))
    {
        let Some((verb, object)) = task.split_once(' ') else {
            return false;
        };
        if !matches!(
            verb,
            "assemble"
                | "build"
                | "configure"
                | "create"
                | "design"
                | "equip"
                | "make"
                | "organize"
                | "plan"
                | "prepare"
                | "provide"
                | "run"
                | "staff"
        ) || !label(object)
        {
            return false;
        }
        list
    } else {
        return false;
    };
    let mut names = list
        .split(',')
        .flat_map(|s| s.split(" and "))
        .map(str::trim);
    for heading in headings {
        let Some(name) = names.next().and_then(|s| s.strip_prefix("one ")) else {
            return false;
        };
        let stem = heading.strip_suffix('s').unwrap_or(heading);
        let name = name.replace('-', " ");
        if !label(&name)
            || heading.is_empty()
            || !(name == *heading
                || name == stem
                || name
                    .strip_prefix(stem)
                    .is_some_and(|rest| rest.starts_with(' ')))
        {
            return false;
        }
    }
    names.next().is_none()
}

fn fixed(s: &str, spec: &MenuSpec, facts: &mut Accounting) -> Option<Vec<u64>> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let (prefix, data) = s.split_at(start);
    // Only a standalone setup term gets added once. Prefixes describing
    // amounts already included in another row are not such a term.
    let meaning = prefix.trim_end().to_ascii_lowercase();
    if let Some(fee) = meaning.strip_prefix("add the entries, plus a single ") {
        if fee != "fee of"
            && !fee
                .strip_suffix(" fee of")
                .is_some_and(|kind| !kind.contains(' ') && label(kind))
        {
            return None;
        }
        facts.additive = true;
    } else if !matches!(
        meaning.as_str(),
        "fixed costs:"
            | "fixed costs are"
            | "fixed overhead:"
            | "fixed setup:"
            | "one-time setup:"
            | "one-time overhead:"
            | "start with a one-time overhead of"
            | "add the common setup once at"
            | "add the setup once at"
            | "add fixed costs of"
    ) {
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
                facts.additive = true;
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

/// Matching a suffix is insufficient in negated, conditional, quoted or
/// disputed language. Accept only the entire affirmative declaration.
fn lock_id(clause: &str) -> Option<&str> {
    let (verb, id) = clause.rsplit_once(' ')?;
    matches!(
        verb.to_ascii_lowercase().as_str(),
        "require"
            | "lock"
            | "keep"
            | "must use"
            | "we must use"
            | "our collaborators voted to require"
    )
    .then_some(id)
}

fn pair(a: &str, b: &str) -> [String; 2] {
    let mut ids = [a.to_owned(), b.to_owned()];
    ids.sort();
    ids
}

/// Cross-check *all* constraints in a provider's proposed menu. A second
/// rule may be decisive even when the first was correctly extracted.
pub(super) fn agrees_with_rules(text: &str, spec: &MenuSpec) -> bool {
    use std::collections::BTreeSet;
    let mut locks = BTreeSet::new();
    let mut bans = BTreeSet::new();
    let (mut no_locks, mut no_bans) = (false, false);
    for raw in text.split_inclusive(['.', ';', '\n', '?', '!']) {
        let clause = raw.trim_end_matches(['.', ';', '\n', '!']).trim();
        if clause.is_empty() {
            continue;
        }
        let lower = clause.to_ascii_lowercase();
        match lower.as_str() {
            "no locks or bans" | "no bans or locks" => {
                no_locks = true;
                no_bans = true;
                continue;
            }
            "no locks" => {
                no_locks = true;
                continue;
            }
            "no bans" | "no exclusions" | "no forbidden pairs" | "no conflicts" => {
                no_bans = true;
                continue;
            }
            _ => {}
        }
        if let Some(id) = lock_id(clause) {
            locks.insert(id);
            continue;
        }
        if let Some(excluded) = exclusions(clause) {
            bans.extend(excluded.iter().map(|[a, b]| pair(a, b)));
            continue;
        }
        if has_word(
            &lower,
            "allow allows ban bans banned cannot choose conflict conflicts exclude excludes excluded excluding forbid forbids forbidden incompatible keep lock locks locked must need needs omit only prohibit prohibited require required requires restrict restricted skip unavailable unless without",
        ) || lower.contains("can't")
        {
            return false;
        }
    }
    (!no_locks || locks.is_empty())
        && (!no_bans || bans.is_empty())
        && locks == spec.locked.iter().map(String::as_str).collect()
        && bans == spec.banned.iter().map(|[a, b]| pair(a, b)).collect()
}

fn exclusions(s: &str) -> Option<Vec<[String; 2]>> {
    let mut pairs = Vec::new();
    let list = [
        "The forbidden pairs are ",
        "Forbidden pairs: ",
        "Banned pairs: ",
        "Ban ",
        "Forbid ",
        "Exclude ",
        "Cannot combine ",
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

fn condition(
    s: &str,
    ids: &[&str],
    spec: &MenuSpec,
    facts: &mut Accounting,
) -> Option<MenuCondition> {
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
    let (base, trigger) = prefix.split_once(" are exact except ")?;
    let trigger = trigger.strip_prefix("that ").unwrap_or(trigger);
    let (subject, verb) = trigger.split_once(ids.join(" and ").as_str())?;
    let subject = subject.trim();
    let applies = matches!(subject, "" | "the" | "any")
        || subject
            .strip_prefix("any ")
            .is_some_and(|name| label(name.strip_suffix(" with").unwrap_or(name)));
    let extra = verb
        .trim()
        .strip_prefix("combination ")
        .unwrap_or(verb.trim());
    let unknown = ["has an extra", "requires an extra", "adds an extra"]
        .iter()
        .find_map(|p| extra.strip_prefix(*p))
        .is_some_and(|rest| {
            matches!(
                rest.trim_start_matches([',', ' ']),
                "unknown" | "unmeasured" | "still unmeasured" | "as yet unknown"
            )
        });
    if !whole_table(&base.to_ascii_lowercase())
        || ids.is_empty()
        || !applies
        || !(unknown || matches!(extra, "adds a" | "adds an unknown"))
        || has_word(
            charge,
            "or and per each twice at least most except if only excluding included without plus",
        )
    {
        return None;
    }
    let mut units = spec
        .units
        .iter()
        .filter(|u| charge.split_whitespace().any(|w| w == *u));
    let unit = units.next()?.clone();
    let (description, suffix) = charge.split_once(&format!(" {unit}"))?;
    if units.next().is_some()
        || !label(&description.to_ascii_lowercase())
        || (!suffix.is_empty() && !suffix.strip_prefix(" for a ").is_some_and(label))
    {
        return None;
    }
    facts.exact = true;
    facts.complete = true;
    Some(MenuCondition::Extra {
        unit,
        when: ids.iter().map(|s| (*s).to_owned()).collect(),
    })
}

fn declaration(s: &str, facts: &mut Accounting) -> bool {
    if let Some((subject, claim)) = s.split_once(" are ")
        && whole_table(subject)
    {
        match claim {
            "exact" => facts.exact = true,
            "additive" => facts.additive = true,
            "exact and complete" | "exact with no further interactions" => {
                facts.exact = true;
                facts.complete = true;
            }
            "exact and additive" | "exact additive costs" | "exact, additive and complete" => {
                facts.exact = true;
                facts.additive = true;
                facts.complete |= claim.ends_with("and complete");
            }
            _ => return false,
        }
        return true;
    }
    let line = s.strip_prefix("there are ").unwrap_or(s);
    if let Some(items) = line.strip_prefix("no other ") {
        match items {
            "interactions" | "costs" | "costs or conflicts" => facts.complete = true,
            "pairs are prohibited" | "conflicts" => (),
            _ => return false,
        }
        return true;
    }
    if s == "costs add"
        || s == "they add across selections"
        || s.strip_suffix(" add across selections")
            .is_some_and(whole_table)
    {
        facts.additive = true;
        return true;
    }
    // Limited contextual framing and the request itself. Anything
    // carrying a number, unit, option or extra restriction is rejected.
    if has_word(
        s,
        "except without must require instead plus or extra per lock unless forbid budget fixed excluding incompatible cannot cap change tax delay charge additional should shall always obligatory mandatory exact additive complete cost costs options values exclude omit skip optional choose select row rows fees",
    ) || any(s, &["at most", "need to", "never use"])
    {
        return false;
    }
    s.strip_prefix("i'm ")
        .and_then(|s| s.split_once(" a "))
        .is_some_and(|(action, what)| {
            action.ends_with("ing") && !action.contains(' ') && label(what)
        })
        || s.strip_prefix("this is ")
            .and_then(|s| s.strip_suffix(" problem"))
            .is_some_and(|s| label(s.strip_prefix("just ").unwrap_or(s)))
        || s.strip_suffix(" have already been specified")
            .is_some_and(label)
        || s.starts_with("what ")
        || s.starts_with("give ")
        || s.starts_with("find ")
}

fn rules(
    clauses: Vec<&str>,
    spec: &mut MenuSpec,
    headings: &[String],
    facts: &mut Accounting,
) -> Option<()> {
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
        if cardinality(l, headings) {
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
                let value = condition(s, &ids, spec, facts)?;
                if spec.condition.replace(value).is_some() {
                    return None;
                }
            } else if let [id] = ids.as_slice()
                && lock_id(s) == Some(*id)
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
        } else if l == "that number has never been timed" {
            matches!(spec.condition, Some(MenuCondition::Extra { .. }))
        } else {
            declaration(l, facts)
        };
        if !consistent {
            return None;
        }
    }
    (per_group
        && (empty_pairs == spec.banned.is_empty())
        && facts.exact
        && facts.additive
        && facts.complete)
        .then_some(())
}

pub(super) fn excludes_exact_addition(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains(['<', '>', '~', '%', '±'])
        || has_word(
            &lower,
            "uncertain sampled inexact not nonadditive instead exclusive strictly incomplete discount discounted twice weighted unless optional optionally omit skip maybe includes included absorbed prepaid waived rebate average partial sometimes excluding unavailable omitting",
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
                "at most",
                "up to",
            ],
        )
}

pub(super) fn extract(text: &str) -> Option<MenuSpec> {
    if text.len() > 16 * 1024 || !text.contains('/') || excludes_exact_addition(text) {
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
    let mut headings = Vec::new();
    let mut clauses = Vec::new();
    for &line in &lines {
        if line.split_whitespace().filter(|w| w.contains('/')).count() >= 2 {
            let (heading, group) = row(line)?;
            headings.push(heading);
            groups.push(group);
        } else {
            for raw in line.split_inclusive(['.', '?', '!', ';']) {
                let s = raw.trim_end_matches(['.', '?', '!', ';']).trim();
                if raw.ends_with('?') && !s.to_ascii_lowercase().starts_with("what ") {
                    return None;
                }
                if !s.is_empty() {
                    clauses.push(s);
                }
            }
        }
    }
    if groups.len() < 2 {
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
            && units
                .iter()
                .all(|unit| has_word(s, &unit.to_ascii_lowercase()))
    })?;
    let mut facts = Accounting::default();
    let target = columns(header, &units, target, &mut facts)?;
    let mut spec = MenuSpec {
        status: MenuStatus::Model,
        evidence: MenuEvidence::ExactAdditive,
        units,
        caps,
        fixed: vec![],
        maximize_within_limit: false,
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
        &mut facts,
    )?;
    rules(clauses, &mut spec, &headings, &mut facts)?;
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
    fn distinguishes_required_choices_from_qualifiers_and_disputes() {
        for clause in [
            "Require MY.",
            "Our collaborators voted to require MY.",
            "We must use MY.",
        ] {
            let spec = extract(&format!("{EXAMPLE}\n{clause}")).unwrap();
            assert_eq!(spec.locked, ["MY"]);
        }
        for clause in [
            "No one voted to require MY.",
            "I doubt we must use MY.",
            "We might have voted to require MY.",
            "Require MY?",
        ] {
            assert!(
                extract(&format!("{EXAMPLE}\n{clause}")).is_none(),
                "{clause}"
            );
        }
        for name in [
            "Motors excluding",
            "Motors without",
            "Unavailable",
            "Motors except",
            "Motors banning",
            "Motors skip",
        ] {
            assert!(
                extract(&EXAMPLE.replace("Motors MX", &format!("{name} MX"))).is_none(),
                "{name}"
            );
        }
    }

    #[test]
    fn requires_an_affirmative_selection_setup_and_full_table_evidence() {
        let explicit = EXAMPLE
            .replace("Choose one", "Select exactly one")
            .replace("Costs are", "All listed costs are")
            .replace("Fixed costs:", "Add fixed costs of");
        let spec = extract(&explicit).unwrap();
        assert_eq!(spec.fixed, [1, 2, 0]);
        assert_eq!(menu::compare(&spec).unwrap().examined, 4);
        let with_fee = explicit.replace(
            "All listed costs are exact, additive and complete.",
            "Costs are additive. All costs are exact except any model with MY has an extra unknown nonnegative fee in USD.",
        );
        let spec = extract(&with_fee).unwrap();
        assert_eq!(
            serde_json::to_value(spec.condition).unwrap(),
            json!({"type":"extra","unit":"USD","when":["MY"]})
        );
        for (from, to) in [
            ("Choose one", "Choose at most one"),
            ("Choose one", "Choose no more than one"),
            ("Choose one", "Choose zero or one"),
            ("Choose one", "You may choose one"),
            ("Choose one", "If possible choose one"),
            ("per row.", "per row?"),
            ("per row.", "per row except Motors."),
            ("Motors MX", "Optional Motors MX"),
            ("Fixed costs:", "Fixed costs already included in Motors:"),
            ("Fixed costs:", "Fixed costs absorbed by Chassis:"),
            ("Fixed costs:", "Fixed costs per row:"),
            ("Fixed costs:", "Fixed costs waived if possible:"),
            ("Fixed costs:", "Fixed costs after rebates are"),
            (
                "Fixed costs:",
                "Add the entries, plus a single waived fee of",
            ),
            ("Costs are", "Some costs are"),
            ("Costs are", "Only the first row costs are"),
            ("Costs are", "All but the last costs are"),
            ("Costs are", "Variable costs are"),
            ("complete.", "complete?"),
            (
                "exact, additive and complete",
                "additive. This is exact and complete",
            ),
            (
                "exact, additive and complete",
                "exact and complete. Some costs add across selections",
            ),
            (
                "exact, additive and complete",
                "exact and additive. No other conflicts",
            ),
            ("Units:", "Some units:"),
            ("Units: kg", "Units: kg minus handling"),
        ] {
            let altered = EXAMPLE.replace(from, to);
            assert_ne!(altered, EXAMPLE);
            assert!(extract(&altered).is_none(), "accepted {altered}");
        }
    }

    #[test]
    fn rejects_qualified_scopes_even_when_they_contain_expected_words() {
        let prompts: Value = serde_json::from_str(OPENINGS).unwrap();
        for (case, from, to) in [
            ("dome-certain", "must fill each", "may fill each"),
            ("dome-certain", "all five tuples", "only four tuples"),
            ("dome-open", "All figures are", "Some figures are"),
            ("dome-open", "G4 has", "G4 sometimes has"),
            ("ring-open", "The tuples are", "Some tuples are"),
            ("ring-open", "They add", "Some add"),
            ("ring-open", "one control", "one preparation"),
            (
                "ring-open",
                "Add the common setup",
                "Subtract the common setup",
            ),
            ("tent-certain", "I have to", "I could"),
            ("tent-certain", "one map", "up to one map"),
            ("tent-open", "Add the entries", "Average the entries"),
            ("tent-open", "combination adds", "combination subtracts"),
            ("tent-open", "These costs are", "Most costs are"),
            ("tent-irrelevant", "any booth", "only a particular booth"),
        ] {
            let brief = prompts[case].as_str().unwrap();
            let altered = brief.replace(from, to);
            assert_ne!(altered, brief);
            assert!(
                extract(&altered).is_none(),
                "accepted {case} {from} => {to}"
            );
        }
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
