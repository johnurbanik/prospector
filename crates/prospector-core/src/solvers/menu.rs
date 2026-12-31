//! Kernel 1. Exact finite menus with one negotiable ceiling. Costs stay
//! integral throughout. A conditional amount is symbolic and never guessed.

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

mod bnb;
mod verification;
pub use verification::{MenuVerification, MenuVerificationScope, verify};

// Keep every serialized integer exact even for JSON clients using doubles.
const MAX_INTEGER: u64 = (1 << 53) - 1;

/// Only an explicit claim of exact, complete additive base costs admits a solve.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MenuEvidence {
    ExactAdditive,
    IndividualP99,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MenuStatus {
    #[default]
    Model,
    Check,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MenuCondition {
    Choice { require: String },
    Extra { unit: String, when: Vec<String> },
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct MenuGroup(pub BTreeMap<String, Vec<u64>>);

// Deriving Deserialize for a BTreeMap would silently accept duplicate option IDs.
impl<'de> Deserialize<'de> for MenuGroup {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct GroupVisitor;
        impl<'de> Visitor<'de> for GroupVisitor {
            type Value = MenuGroup;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of option IDs and cost vectors")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut group = BTreeMap::new();
                while let Some((id, costs)) = map.next_entry()? {
                    if group.insert(id, costs).is_some() {
                        return Err(de::Error::custom("duplicate option ID"));
                    }
                }
                Ok(MenuGroup(group))
            }
        }
        deserializer.deserialize_map(GroupVisitor)
    }
}

/// No default costs, commitments or exclusions. All vectors use the unit order.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuSpec {
    #[serde(default)]
    pub status: MenuStatus,
    pub evidence: MenuEvidence,
    pub units: Vec<String>,
    pub caps: Vec<u64>,
    pub fixed: Vec<u64>,
    pub target: String,
    /// Opt in only when more of the target is valuable and its cap is firm.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximize_within_limit: bool,
    pub groups: Vec<MenuGroup>,
    pub banned: Vec<[String; 2]>,
    pub locked: Vec<String>,
    pub condition: Option<MenuCondition>,
    #[serde(default)]
    pub support: Vec<String>,
}

/// A witness and its tight lower bound. In a fee branch these are base values.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuPlan {
    pub options: Vec<String>,
    pub totals: Vec<u64>,
    pub at: u64,
    pub limit: u64,
    pub increase: u64,
}

/// Inclusive integer interval. A null upper endpoint means unbounded. When
/// adds_extra is true, add the full unknown amount once to the indicated unit.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuStep {
    pub from: u64,
    pub through: Option<u64>,
    pub adds_extra: bool,
    pub base: Option<MenuPlan>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MenuOutcome {
    Exact {
        best: Option<MenuPlan>,
    },
    Choice {
        require: String,
        free: Option<MenuPlan>,
        required: Option<MenuPlan>,
    },
    Extra {
        unit: String,
        when: Vec<String>,
        safe: Option<MenuPlan>,
        affected: Option<MenuPlan>,
        changes_answer: bool,
        switch: Option<u64>,
        steps: Vec<MenuStep>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuRange {
    /// Endpoints of the feasible set. Intermediate amounts can have gaps.
    pub least: Option<MenuPlan>,
    pub most: Option<MenuPlan>,
    /// First eligible amount above the target cap, if any.
    pub next: Option<MenuPlan>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuReport {
    pub units: Vec<String>,
    pub target: String,
    pub caps: Vec<u64>,
    /// The complete Cartesian product, including forbidden combinations.
    pub examined: u64,
    /// Choices respecting all rules and non-target ceilings at zero extra cost.
    pub eligible: u64,
    pub outcome: MenuOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<MenuRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<MenuVerification>,
    pub summary: String,
}

fn valid_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.trim() == s && !s.chars().any(char::is_control)
}

fn amount(value: u64) -> Result<u64, String> {
    if value > MAX_INTEGER {
        return Err(
            "An amount exceeds the exact JSON integer range. Use a coarser unit only if the conversion is exact.".into(),
        );
    }
    Ok(value)
}

fn column(spec: &MenuSpec, unit: &str) -> Result<usize, String> {
    spec.units
        .iter()
        .position(|u| u == unit)
        .ok_or_else(|| "Use an existing unit for the target and any extra amount.".into())
}

struct Menu<'a> {
    spec: &'a MenuSpec,
    target: usize,
    count: u64,
    options: Vec<(&'a str, &'a [u64])>,
    banned: Vec<[(usize, usize); 2]>,
    locked: Vec<(usize, usize)>,
    trigger: Vec<(usize, usize)>,
}

#[derive(Clone)]
struct Candidate {
    selected: Vec<usize>,
    totals: Vec<u64>,
}

impl<'a> Menu<'a> {
    fn prepare(spec: &'a MenuSpec) -> Result<Self, String> {
        match spec.evidence {
            MenuEvidence::ExactAdditive => {}
            MenuEvidence::IndividualP99 => return Err("Individual p99s cannot establish an end-to-end p99. Obtain joint traces or a measured end-to-end guarantee for each candidate.".into()),
            MenuEvidence::Unknown => return Err("Confirm exact additive costs and all interactions before comparing this menu.".into()),
        }
        if spec.maximize_within_limit && spec.condition.is_some() {
            return Err("Maximizing within a limit requires known costs and settled choices. Resolve the condition first.".into());
        }
        if spec.support.iter().any(|s| s.trim().is_empty()) {
            return Err("Supporting quotes must be nonempty.".into());
        }
        let width = spec.units.len();
        if width == 0
            || spec.caps.len() != width
            || spec.fixed.len() != width
            || spec.units.iter().any(|s| !valid_label(s))
            || spec.units.iter().collect::<BTreeSet<_>>().len() != width
        {
            return Err("Use distinct units with a cap and fixed cost for each.".into());
        }
        let target = column(spec, &spec.target)?;
        for &value in spec.caps.iter().chain(&spec.fixed) {
            amount(value)?;
        }
        if spec.groups.is_empty() {
            return Err("Provide at least one group.".into());
        }
        let mut count = 1_u64;
        let mut options = Vec::new();
        let mut positions = BTreeMap::new();
        for (stage, group) in spec.groups.iter().enumerate() {
            if group.0.is_empty() {
                return Err("Each group needs at least one option.".into());
            }
            count = count
                .saturating_mul(group.0.len() as u64)
                .min(MAX_INTEGER);
            for (id, costs) in &group.0 {
                let slot = options.len();
                if !valid_label(id) || positions.insert(id.as_str(), (stage, slot)).is_some() {
                    return Err("Use unique, nonempty option IDs of at most 64 bytes.".into());
                }
                if costs.len() != width {
                    return Err(format!("Supply a cost in every unit for {id}."));
                }
                for &value in costs {
                    amount(value)?;
                }
                options.push((id.as_str(), costs.as_slice()));
            }
        }
        let locate = |ids: &[String]| -> Result<Vec<(usize, usize)>, String> {
            if ids.len() > spec.groups.len() {
                return Err("Reference at most one option per group in each rule.".into());
            }
            let mut seen = BTreeSet::new();
            let mut selected = Vec::with_capacity(ids.len());
            for id in ids {
                let &(stage, slot) = positions
                    .get(id.as_str())
                    .ok_or("A rule references an unknown option.")?;
                if !seen.insert(stage) {
                    return Err(
                        "A rule repeats a group. Reference at most one option per group.".into(),
                    );
                }
                selected.push((stage, slot));
            }
            selected.sort_unstable();
            Ok(selected)
        };
        let locked = locate(&spec.locked)?;
        let mut banned_set = BTreeSet::new();
        for pair in &spec.banned {
            let entries = locate(pair)?;
            let [a, b] = entries.as_slice() else {
                return Err("Each forbidden pair must name two distinct groups.".into());
            };
            if !banned_set.insert([*a, *b]) {
                return Err("List each forbidden pair only once.".into());
            }
        }
        let trigger = match &spec.condition {
            None => Vec::new(),
            Some(MenuCondition::Choice { require }) => {
                let entries = locate(std::slice::from_ref(require))?;
                if locked.contains(&entries[0]) {
                    return Err(
                        "The proposed requirement is already locked. Resolve this contradiction."
                            .into(),
                    );
                }
                entries
            }
            Some(MenuCondition::Extra { unit, when }) => {
                column(spec, unit)?;
                if when.is_empty() {
                    return Err("Name the options that together incur the extra amount.".into());
                }
                locate(when)?
            }
        };
        Ok(Self {
            spec,
            target,
            count,
            options,
            banned: banned_set.into_iter().collect(),
            locked,
            trigger,
        })
    }

    fn eligible(&self) -> Result<Vec<Candidate>, String> {
        let mut rows = Vec::new();
        let width = self.spec.units.len();
        let n_groups = self.spec.groups.len();
        let mut selected = vec![0usize; n_groups];
        let mut totals = vec![0u64; width];
        // Decode a mixed-radix index in group order. Reuse scratch buffers so
        // rejected combinations perform zero heap allocations while supporting
        // arbitrary column, group and option counts.
        for mut index in 0..self.count {
            totals.copy_from_slice(&self.spec.fixed);
            let mut start = self.options.len();
            for (g_idx, group) in self.spec.groups.iter().enumerate().rev() {
                let size = group.0.len();
                start -= size;
                let slot = start + index as usize % size;
                index /= size as u64;
                selected[g_idx] = slot;
                for (total, cost) in totals.iter_mut().zip(self.options[slot].1) {
                    *total = amount(total.checked_add(*cost).ok_or("Cost overflow.")?)?;
                }
            }
            if self.locked.iter().all(|&(g, slot)| selected[g] == slot)
                && !self
                    .banned
                    .iter()
                    .any(|&[(g1, s1), (g2, s2)]| selected[g1] == s1 && selected[g2] == s2)
                && (0..width).all(|i| i == self.target || totals[i] <= self.spec.caps[i])
            {
                rows.push(Candidate {
                    selected: selected.clone(),
                    totals: totals.clone(),
                });
            }
        }
        Ok(rows)
    }

    fn plan(&self, row: &Candidate) -> MenuPlan {
        let at = row.totals[self.target];
        let cap = self.spec.caps[self.target];
        let options = row
            .selected
            .iter()
            .map(|&slot| self.options[slot].0.to_owned())
            .collect();
        MenuPlan {
            options,
            totals: row.totals.clone(),
            at,
            limit: cap.max(at),
            increase: at.saturating_sub(cap),
        }
    }

    fn triggered(&self, row: &Candidate) -> bool {
        self.trigger
            .iter()
            .all(|&(g, slot)| row.selected[g] == slot)
    }
}

impl Menu<'_> {
    // Never infer that spending more is preferable to spending less. Expose
    // both ends of the feasible set when they lead to different decisions.
    fn range(&self, rows: &[Candidate]) -> Option<MenuRange> {
        if self.spec.condition.is_some() {
            return None;
        }
        let cost = |row: &&Candidate| row.totals[self.target];
        let cap = self.spec.caps[self.target];
        let feasible = rows.iter().filter(|row| cost(row) <= cap);
        let least = feasible.clone().min_by_key(cost);
        // Unlike max_by_key this preserves the first witness on a tie.
        let most = feasible.min_by_key(|row| std::cmp::Reverse(cost(row)));
        if !self.spec.maximize_within_limit
            && least.map(|r| r.totals[self.target]) == most.map(|r| r.totals[self.target])
        {
            return None;
        }
        let next = rows.iter().filter(|row| cost(row) > cap).min_by_key(cost);
        Some(MenuRange {
            least: least.map(|row| self.plan(row)),
            most: most.map(|row| self.plan(row)),
            next: next.map(|row| self.plan(row)),
        })
    }

    fn outcome(
        &self,
        rows: &mut [Candidate],
        range: Option<&MenuRange>,
    ) -> Result<MenuOutcome, String> {
        let best = |required: bool| {
            rows.iter()
                .filter(|row| !required || self.triggered(row))
                .min_by_key(|row| row.totals[self.target])
                .map(|row| self.plan(row))
        };
        match &self.spec.condition {
            None => Ok(MenuOutcome::Exact {
                best: if self.spec.maximize_within_limit {
                    range.and_then(|r| r.most.clone())
                } else {
                    best(false)
                },
            }),
            Some(MenuCondition::Choice { require }) => Ok(MenuOutcome::Choice {
                require: require.clone(),
                free: best(false),
                required: best(true),
            }),
            Some(MenuCondition::Extra { unit, when }) => {
                let col = column(self.spec, unit)?;
                // Among ties, prefer an exempt plan, then the most headroom.
                rows.sort_by_key(|row| {
                    (
                        row.totals[self.target],
                        self.triggered(row),
                        row.totals[col],
                    )
                });
                let first = |charged| {
                    rows.iter()
                        .find(|r| self.triggered(r) == charged)
                        .map(|r| self.plan(r))
                };
                let affected = first(true);
                let safe = first(false);
                let changes_answer = affected
                    .as_ref()
                    .is_some_and(|a| safe.as_ref().is_none_or(|s| a.increase < s.increase));
                let (switch, steps) = if col == self.target {
                    target_steps(affected.as_ref(), safe.as_ref())
                } else {
                    (None, self.hard_steps(rows, col)?)
                };
                Ok(MenuOutcome::Extra {
                    unit: unit.clone(),
                    when: when.clone(),
                    safe,
                    affected,
                    changes_answer,
                    switch,
                    steps,
                })
            }
        }
    }

    // A charged row only loses feasibility as the amount rises. In ascending
    // target order it wins exactly the portion of its prefix [0, slack] that
    // earlier rows did not cover. The first exempt row covers the entire tail.
    fn hard_steps(&self, rows: &[Candidate], col: usize) -> Result<Vec<MenuStep>, String> {
        let mut steps = Vec::new();
        let mut from = 0;
        for row in rows {
            let charged = self.triggered(row);
            let through = charged.then(|| self.spec.caps[col] - row.totals[col]);
            if through.is_some_and(|end| end < from) {
                continue;
            }
            steps.push(MenuStep {
                from,
                through,
                adds_extra: charged,
                base: Some(self.plan(row)),
            });
            let Some(end) = through else { return Ok(steps) };
            from = amount(end.checked_add(1).ok_or("Threshold overflow.")?)?;
        }
        steps.push(MenuStep {
            from,
            through: None,
            adds_extra: false,
            base: None,
        });
        Ok(steps)
    }
}

// Every affected target cost rises at the same rate. At equality use the
// constant fallback, while preserving the tie in the report.
fn target_steps(
    affected: Option<&MenuPlan>,
    safe: Option<&MenuPlan>,
) -> (Option<u64>, Vec<MenuStep>) {
    let switch = match (affected, safe) {
        (Some(a), Some(s)) => s.at.checked_sub(a.at),
        _ => None,
    };
    let mut steps = Vec::new();
    if affected.is_some() && safe.is_none() {
        steps.push(MenuStep {
            from: 0,
            through: None,
            adds_extra: true,
            base: affected.cloned(),
        });
    } else {
        if let Some(end) = switch.and_then(|tie| tie.checked_sub(1)) {
            steps.push(MenuStep {
                from: 0,
                through: Some(end),
                adds_extra: true,
                base: affected.cloned(),
            });
        }
        steps.push(MenuStep {
            from: switch.unwrap_or(0),
            through: None,
            adds_extra: false,
            base: safe.cloned(),
        });
    }
    (switch, steps)
}

/// Compare complete menus only. An invalid model or exhausted budget returns
/// an error, never a partial optimum. An infeasible branch has a null witness.
pub fn compare(spec: &MenuSpec) -> Result<MenuReport, String> {
    let menu = Menu::prepare(spec)?;
    if menu.count > bnb::EXHAUSTIVE_CENSUS_LIMIT {
        return bnb::compare_bnb(&menu);
    }
    let mut rows = menu.eligible()?;
    let range = menu.range(&rows);
    let outcome = menu.outcome(&mut rows, range.as_ref())?;
    let summary = menu.describe(&outcome, range.as_ref());
    let mut report = MenuReport {
        units: spec.units.clone(),
        target: spec.target.clone(),
        caps: spec.caps.clone(),
        examined: menu.count,
        eligible: rows.len() as u64,
        outcome,
        range,
        verification: None,
        summary,
    };
    report.verification = Some(verify(spec, &report)?);
    Ok(report)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuRival {
    pub excluded: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<MenuOutcome>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuObjectiveBound {
    pub base: u64,
    pub independent: Vec<u64>,
    pub direction: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuEliminationCount {
    pub column: String,
    #[serde(rename = "eliminatedBetter")]
    pub eliminated_better: u64,
    #[serde(rename = "uniquelyEliminatedBetter")]
    pub uniquely_eliminated_better: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuFunnel {
    pub examined: u64,
    #[serde(rename = "lockValid")]
    pub lock_valid: u64,
    #[serde(rename = "pairValid")]
    pub pair_valid: u64,
    pub feasible: u64,
    #[serde(
        rename = "feasibleCountCapped",
        default,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub feasible_count_capped: bool,
    #[serde(rename = "strictlyBetterInfeasible")]
    pub strictly_better_infeasible: u64,
    #[serde(rename = "eliminatedBy", default, skip_serializing_if = "Vec::is_empty")]
    pub eliminated_by: Vec<MenuEliminationCount>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuTieSummary {
    pub count: u64,
    pub witnesses: Vec<MenuPlan>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuRunnerUp {
    pub objective: u64,
    pub gap: u64,
    pub count: u64,
    pub witnesses: Vec<MenuPlan>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuSensitivityFlip {
    pub target: String,
    #[serde(rename = "firstBetter", skip_serializing_if = "Option::is_none")]
    pub first_better: Option<Option<MenuPlan>>,
    #[serde(rename = "objectiveAtThreshold", skip_serializing_if = "Option::is_none")]
    pub objective_at_threshold: Option<u64>,
    #[serde(rename = "lastNonImprovingCap", skip_serializing_if = "Option::is_none")]
    pub last_non_improving_cap: Option<u64>,
    #[serde(rename = "admittedBetterCount", skip_serializing_if = "Option::is_none")]
    pub admitted_better_count: Option<u64>,
    #[serde(rename = "tiedWitnesses", default, skip_serializing_if = "Vec::is_empty")]
    pub tied_witnesses: Vec<MenuPlan>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchecked: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuSensitivity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impossible: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flips: Vec<MenuSensitivityFlip>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuConstraintMargin {
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound: Option<u64>,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slack: Option<i64>,
    pub satisfied: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuInfeasibleDiagnosis {
    #[serde(rename = "lockConflict", default, skip_serializing_if = "std::ops::Not::not")]
    pub lock_conflict: bool,
    #[serde(rename = "pairConflictOnly", default, skip_serializing_if = "std::ops::Not::not")]
    pub pair_conflict_only: bool,
    #[serde(rename = "minimalBlockingColumns", default, skip_serializing_if = "Vec::is_empty")]
    pub minimal_blocking_columns: Vec<String>,
    #[serde(rename = "minJointRelaxation", skip_serializing_if = "Option::is_none")]
    pub min_joint_relaxation: Option<BTreeMap<String, u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuAnalysis {
    #[serde(flatten)]
    pub report: MenuReport,
    pub funnel: MenuFunnel,
    #[serde(rename = "optimalTies", skip_serializing_if = "Option::is_none")]
    pub optimal_ties: Option<MenuTieSummary>,
    #[serde(rename = "runnerUp", skip_serializing_if = "Option::is_none")]
    pub runner_up: Option<MenuRunnerUp>,
    #[serde(rename = "winnerMargins", skip_serializing_if = "Option::is_none")]
    pub winner_margins: Option<BTreeMap<String, MenuConstraintMargin>>,
    #[serde(rename = "runnerUpMargins", skip_serializing_if = "Option::is_none")]
    pub runner_up_margins: Option<BTreeMap<String, MenuConstraintMargin>>,
    #[serde(rename = "infeasibleDiagnosis", skip_serializing_if = "Option::is_none")]
    pub infeasible_diagnosis: Option<MenuInfeasibleDiagnosis>,
    pub rivals: Vec<MenuRival>,
    #[serde(rename = "objectiveBound")]
    pub objective_bound: MenuObjectiveBound,
    #[serde(rename = "omittedExclusions")]
    pub omitted_exclusions: usize,
    pub sensitivity: MenuSensitivity,
}

fn strict_improvement_spec(spec: &MenuSpec, winner: &MenuPlan) -> Result<Option<MenuSpec>, ()> {
    let j = column(spec, &spec.target).map_err(|_| ())?;
    let next = if spec.maximize_within_limit {
        let Some(v) = winner.totals[j].checked_add(1) else {
            return Ok(None);
        };
        if v > spec.caps[j] || v > MAX_INTEGER {
            return Ok(None);
        }
        v
    } else {
        let Some(v) = winner.totals[j].checked_sub(1) else {
            return Ok(None);
        };
        v
    };
    if !spec.maximize_within_limit {
        let mut better = spec.clone();
        better.caps[j] = next;
        return Ok(Some(better));
    }
    let peaks: Vec<u64> = spec
        .groups
        .iter()
        .map(|g| g.0.values().map(|v| v[j]).max().unwrap_or(0))
        .collect();
    let ceiling = peaks
        .iter()
        .try_fold(spec.fixed[j], |acc, &p| acc.checked_add(p))
        .filter(|&c| c <= MAX_INTEGER)
        .ok_or(())?;
    if ceiling < next {
        return Ok(None);
    }
    let mut label = "shortfall".to_owned();
    while spec.units.contains(&label) {
        label.push('1');
    }
    let mut better = spec.clone();
    better.maximize_within_limit = false;
    better.units.push(label);
    better.caps.push(ceiling - next);
    better.fixed.push(0);
    for (g, &peak) in better.groups.iter_mut().zip(&peaks) {
        for vals in g.0.values_mut() {
            vals.push(peak - vals[j]);
        }
    }
    Ok(Some(better))
}

/// Single zero-allocation census computing exact filter funnel counts
/// (examined -> lockValid -> pairValid -> feasible), binding-constraint
/// eliminations, all tied optimal witnesses, and distinct-objective runner-up ties.
fn proof_census(
    menu: &Menu<'_>,
    winner: Option<&MenuPlan>,
) -> Result<(MenuFunnel, Option<MenuTieSummary>, Option<MenuRunnerUp>), String> {
    if menu.count > bnb::EXHAUSTIVE_CENSUS_LIMIT {
        return bnb::proof_census_bnb(menu, winner);
    }
    const MAX_OPT_WITNESSES: usize = 16;
    const MAX_RUNNER_WITNESSES: usize = 8;

    let width = menu.spec.units.len();
    let n_groups = menu.spec.groups.len();
    let maximize = menu.spec.maximize_within_limit;
    let target = menu.target;
    let feasible_win = winner.filter(|w| w.increase == 0);

    let mut selected = vec![0usize; n_groups];
    let mut totals = vec![0u64; width];

    let mut lock_valid = 0u64;
    let mut pair_valid = 0u64;
    let mut feasible = 0u64;
    let mut strictly_better_infeasible = 0u64;
    let mut eliminated_better = vec![0u64; width];
    let mut uniquely_eliminated_better = vec![0u64; width];

    let mut opt_count = 0u64;
    let mut opt_witnesses: Vec<MenuPlan> = Vec::new();
    let mut runner_obj: Option<u64> = None;
    let mut runner_count = 0u64;
    let mut runner_witnesses: Vec<MenuPlan> = Vec::new();

    for mut index in 0..menu.count {
        totals.copy_from_slice(&menu.spec.fixed);
        let mut start = menu.options.len();
        for (g_idx, group) in menu.spec.groups.iter().enumerate().rev() {
            let size = group.0.len();
            start -= size;
            let slot = start + index as usize % size;
            index /= size as u64;
            selected[g_idx] = slot;
            for (total, cost) in totals.iter_mut().zip(menu.options[slot].1) {
                *total = amount(total.checked_add(*cost).ok_or("Cost overflow.")?)?;
            }
        }
        if !menu.locked.iter().all(|&(g, slot)| selected[g] == slot) {
            continue;
        }
        lock_valid += 1;
        if menu
            .banned
            .iter()
            .any(|&[(g1, s1), (g2, s2)]| selected[g1] == s1 && selected[g2] == s2)
        {
            continue;
        }
        pair_valid += 1;

        let mut breach_count = 0usize;
        let mut only_breach = 0usize;
        for c in 0..width {
            if totals[c] > menu.spec.caps[c] {
                breach_count += 1;
                only_breach = c;
            }
        }
        if breach_count == 0 {
            feasible += 1;
            if let Some(win) = feasible_win {
                let obj = totals[target];
                if obj == win.at {
                    opt_count += 1;
                    if opt_witnesses.len() < MAX_OPT_WITNESSES {
                        opt_witnesses.push(menu.plan(&Candidate {
                            selected: selected.clone(),
                            totals: totals.clone(),
                        }));
                    }
                } else {
                    let is_strictly_worse = if maximize { obj < win.at } else { obj > win.at };
                    if is_strictly_worse {
                        let better_than_runner = match runner_obj {
                            None => true,
                            Some(cur) if maximize => obj > cur,
                            Some(cur) => obj < cur,
                        };
                        if better_than_runner {
                            runner_obj = Some(obj);
                            runner_count = 1;
                            runner_witnesses.clear();
                            runner_witnesses.push(menu.plan(&Candidate {
                                selected: selected.clone(),
                                totals: totals.clone(),
                            }));
                        } else if runner_obj == Some(obj) {
                            runner_count += 1;
                            if runner_witnesses.len() < MAX_RUNNER_WITNESSES {
                                runner_witnesses.push(menu.plan(&Candidate {
                                    selected: selected.clone(),
                                    totals: totals.clone(),
                                }));
                            }
                        }
                    }
                }
            }
        } else if let Some(win) = feasible_win {
            let obj = totals[target];
            let strictly_better = if maximize {
                obj > win.at && obj <= menu.spec.caps[target]
            } else {
                obj < win.at
            };
            if strictly_better {
                strictly_better_infeasible += 1;
                for c in 0..width {
                    if totals[c] > menu.spec.caps[c] {
                        eliminated_better[c] += 1;
                    }
                }
                if breach_count == 1 {
                    uniquely_eliminated_better[only_breach] += 1;
                }
            }
        }
    }

    let eliminated_by: Vec<MenuEliminationCount> = (0..width)
        .filter(|&c| menu.spec.caps[c] < MAX_INTEGER && eliminated_better[c] > 0)
        .map(|c| MenuEliminationCount {
            column: menu.spec.units[c].clone(),
            eliminated_better: eliminated_better[c],
            uniquely_eliminated_better: uniquely_eliminated_better[c],
        })
        .collect();

    let funnel = MenuFunnel {
        examined: menu.count,
        lock_valid,
        pair_valid,
        feasible,
        feasible_count_capped: false,
        strictly_better_infeasible,
        eliminated_by,
    };
    let optimal_ties = feasible_win.map(|_| {
        opt_witnesses.sort_by(|a, b| a.options.cmp(&b.options));
        MenuTieSummary {
            count: opt_count,
            truncated: opt_count as usize > opt_witnesses.len(),
            witnesses: opt_witnesses,
        }
    });
    let runner_up = feasible_win.and_then(|win| {
        let obj = runner_obj?;
        runner_witnesses.sort_by(|a, b| a.options.cmp(&b.options));
        Some(MenuRunnerUp {
            objective: obj,
            gap: obj.abs_diff(win.at),
            count: runner_count,
            truncated: runner_count as usize > runner_witnesses.len(),
            witnesses: runner_witnesses,
        })
    });
    Ok((funnel, optimal_ties, runner_up))
}

/// Run the full menu comparison, proof-grade filter funnel, optimal & runner-up
/// tie census, per-option exclusion rivals, independent group bound, and
/// reoptimized single-constraint sensitivity flips in one pass.
pub fn analyze(spec: &MenuSpec) -> Result<MenuAnalysis, String> {
    let report = compare(spec)?;
    let menu = Menu::prepare(spec)?;
    let target_idx = column(spec, &spec.target)?;
    let independent: Vec<u64> = spec
        .groups
        .iter()
        .map(|g| {
            let iter = g.0.values().map(|v| v[target_idx]);
            if spec.maximize_within_limit {
                iter.max().unwrap_or(0)
            } else {
                iter.min().unwrap_or(0)
            }
        })
        .collect();
    let objective_bound = MenuObjectiveBound {
        base: spec.fixed[target_idx],
        independent,
        direction: if spec.maximize_within_limit {
            "upper".into()
        } else {
            "lower".into()
        },
    };

    let winner = match &report.outcome {
        MenuOutcome::Exact { best } => best.as_ref(),
        _ => None,
    };
    let (funnel, optimal_ties, runner_up) = proof_census(&menu, winner)?;

    let mut rivals = Vec::new();
    if let Some(win) = winner {
        for id in &win.options {
            if spec.locked.contains(id) {
                continue;
            }
            let has_alt = spec
                .groups
                .iter()
                .any(|g| g.0.contains_key(id) && g.0.len() > 1);
            if !has_alt {
                continue;
            }
            let mut reduced = spec.clone();
            for g in &mut reduced.groups {
                g.0.remove(id);
            }
            reduced.banned.retain(|pair| pair[0] != *id && pair[1] != *id);
            match compare(&reduced) {
                Ok(other) => rivals.push(MenuRival {
                    excluded: id.clone(),
                    outcome: Some(other.outcome),
                    unchecked: false,
                }),
                Err(_) => rivals.push(MenuRival {
                    excluded: id.clone(),
                    outcome: None,
                    unchecked: true,
                }),
            }
        }
    }

    let sensitivity = match winner {
        None => MenuSensitivity {
            skipped: Some("No feasible winner.".into()),
            ..Default::default()
        },
        Some(win) if win.increase > 0 => MenuSensitivity {
            skipped: Some("No feasible winner.".into()),
            ..Default::default()
        },
        Some(win) => match strict_improvement_spec(spec, win) {
            Ok(None) => MenuSensitivity {
                impossible: Some("No strict improvement within the objective bounds.".into()),
                ..Default::default()
            },
            Err(()) => MenuSensitivity {
                skipped: Some(
                    "Cannot represent a lower bound in the available columns or precision.".into(),
                ),
                ..Default::default()
            },
            Ok(Some(better)) => {
                let mut flips = Vec::new();
                for (j, unit) in spec.units.iter().enumerate() {
                    if j == target_idx || spec.caps[j] >= MAX_INTEGER {
                        continue;
                    }
                    let mut relax_spec = better.clone();
                    relax_spec.target = unit.clone();
                    match compare(&relax_spec) {
                        Err(_) => flips.push(MenuSensitivityFlip {
                            target: unit.clone(),
                            first_better: None,
                            objective_at_threshold: None,
                            last_non_improving_cap: None,
                            admitted_better_count: None,
                            tied_witnesses: Vec::new(),
                            unchecked: true,
                        }),
                        Ok(res) => {
                            let best = match res.outcome {
                                MenuOutcome::Exact { best } => best,
                                _ => None,
                            };
                            let Some(best_plan) = best else {
                                flips.push(MenuSensitivityFlip {
                                    target: unit.clone(),
                                    first_better: Some(None),
                                    objective_at_threshold: None,
                                    last_non_improving_cap: None,
                                    admitted_better_count: Some(0),
                                    tied_witnesses: Vec::new(),
                                    unchecked: false,
                                });
                                continue;
                            };
                            let mut reopt = spec.clone();
                            reopt.caps[j] = best_plan.at;
                            match compare(&reopt) {
                                Ok(ranked) => {
                                    let plan = match ranked.outcome {
                                        MenuOutcome::Exact { best } => best,
                                        _ => None,
                                    };
                                    let improves = plan.as_ref().is_some_and(|p| {
                                        p.increase == 0
                                            && p.totals[j] == best_plan.at
                                            && if spec.maximize_within_limit {
                                                p.at > win.at
                                            } else {
                                                p.at < win.at
                                            }
                                    });
                                    if let Some(p) = plan.filter(|_| improves) {
                                        let obj_at = p.at;
                                        let mut admitted_better = 0u64;
                                        let mut tied_witnesses = Vec::new();
                                        if let Ok(rm) = Menu::prepare(&reopt) {
                                            if rm.count > bnb::EXHAUSTIVE_CENSUS_LIMIT {
                                                if let Ok((adm, tw)) = bnb::threshold_better_bnb(
                                                    &rm,
                                                    win.at,
                                                    obj_at,
                                                    &best_plan,
                                                ) {
                                                    admitted_better = adm;
                                                    tied_witnesses = tw;
                                                }
                                            } else if let Ok(rrows) = rm.eligible() {
                                                for row in &rrows {
                                                    let obj = row.totals[target_idx];
                                                    if obj > reopt.caps[target_idx] {
                                                        continue;
                                                    }
                                                    let is_better = if spec.maximize_within_limit {
                                                        obj > win.at
                                                    } else {
                                                        obj < win.at
                                                    };
                                                    if is_better {
                                                        admitted_better += 1;
                                                        if obj == obj_at && tied_witnesses.len() < 8
                                                        {
                                                            let mut w = rm.plan(row);
                                                            w.at = best_plan.at;
                                                            w.limit = best_plan.limit;
                                                            w.increase = best_plan.increase;
                                                            tied_witnesses.push(w);
                                                        }
                                                    }
                                                }
                                                tied_witnesses
                                                    .sort_by(|a, b| a.options.cmp(&b.options));
                                            }
                                        }
                                        let merged = MenuPlan {
                                            options: p.options,
                                            totals: p.totals,
                                            at: best_plan.at,
                                            limit: best_plan.limit,
                                            increase: best_plan.increase,
                                        };
                                        flips.push(MenuSensitivityFlip {
                                            target: unit.clone(),
                                            first_better: Some(Some(merged)),
                                            objective_at_threshold: Some(obj_at),
                                            last_non_improving_cap: best_plan.at.checked_sub(1),
                                            admitted_better_count: Some(admitted_better),
                                            tied_witnesses,
                                            unchecked: false,
                                        });
                                    } else {
                                        flips.push(MenuSensitivityFlip {
                                            target: unit.clone(),
                                            first_better: None,
                                            objective_at_threshold: None,
                                            last_non_improving_cap: None,
                                            admitted_better_count: None,
                                            tied_witnesses: Vec::new(),
                                            unchecked: true,
                                        });
                                    }
                                }
                                Err(_) => flips.push(MenuSensitivityFlip {
                                    target: unit.clone(),
                                    first_better: None,
                                    objective_at_threshold: None,
                                    last_non_improving_cap: None,
                                    admitted_better_count: None,
                                    tied_witnesses: Vec::new(),
                                    unchecked: true,
                                }),
                            }
                        }
                    }
                }
                MenuSensitivity {
                    flips,
                    omitted: 0,
                    ..Default::default()
                }
            }
        },
    };

    let winner_margins = winner
        .filter(|w| w.increase == 0)
        .map(|w| compute_spec_margins(spec, &w.totals));
    let runner_up_margins = runner_up
        .as_ref()
        .and_then(|ru| ru.witnesses.first())
        .map(|w| compute_spec_margins(spec, &w.totals));
    let infeasible_diagnosis = if funnel.feasible == 0 {
        Some(diagnose_infeasible(&menu, &funnel))
    } else {
        None
    };

    Ok(MenuAnalysis {
        report,
        funnel,
        optimal_ties,
        runner_up,
        winner_margins,
        runner_up_margins,
        infeasible_diagnosis,
        rivals,
        objective_bound,
        omitted_exclusions: 0,
        sensitivity,
    })
}

fn compute_spec_margins(spec: &MenuSpec, totals: &[u64]) -> BTreeMap<String, MenuConstraintMargin> {
    let mut out = BTreeMap::new();
    for ((u, &tot), &cap) in spec.units.iter().zip(totals).zip(&spec.caps) {
        if cap >= MAX_INTEGER {
            out.insert(
                u.clone(),
                MenuConstraintMargin {
                    total: tot,
                    bound: None,
                    op: "<=".into(),
                    slack: None,
                    satisfied: true,
                },
            );
        } else {
            let slack = (cap as i128 - tot as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
            out.insert(
                u.clone(),
                MenuConstraintMargin {
                    total: tot,
                    bound: Some(cap),
                    op: "<=".into(),
                    slack: Some(slack),
                    satisfied: tot <= cap,
                },
            );
        }
    }
    out
}

fn diagnose_infeasible(menu: &Menu<'_>, funnel: &MenuFunnel) -> MenuInfeasibleDiagnosis {
    if menu.count > bnb::EXHAUSTIVE_CENSUS_LIMIT {
        return bnb::diagnose_infeasible_bnb(menu, funnel);
    }
    if funnel.lock_valid == 0 {
        return MenuInfeasibleDiagnosis {
            lock_conflict: true,
            pair_conflict_only: false,
            minimal_blocking_columns: Vec::new(),
            min_joint_relaxation: None,
            witness: None,
        };
    }
    if funnel.pair_valid == 0 {
        return MenuInfeasibleDiagnosis {
            lock_conflict: false,
            pair_conflict_only: true,
            minimal_blocking_columns: Vec::new(),
            min_joint_relaxation: None,
            witness: None,
        };
    }
    let width = menu.spec.units.len();
    let n_groups = menu.spec.groups.len();
    let mut selected = vec![0usize; n_groups];
    let mut totals = vec![0u64; width];
    let mut best_overrun: Option<(u128, Vec<String>, BTreeMap<String, u64>)> = None;
    let mut col_always_violated = vec![true; width];

    for mut index in 0..menu.count {
        totals.copy_from_slice(&menu.spec.fixed);
        let mut start = menu.options.len();
        let mut ok_add = true;
        for (g_idx, group) in menu.spec.groups.iter().enumerate().rev() {
            let size = group.0.len();
            start -= size;
            let slot = start + index as usize % size;
            index /= size as u64;
            selected[g_idx] = slot;
            for (total, cost) in totals.iter_mut().zip(menu.options[slot].1) {
                match total.checked_add(*cost).and_then(|v| amount(v).ok()) {
                    Some(v) => *total = v,
                    None => {
                        ok_add = false;
                        break;
                    }
                }
            }
            if !ok_add {
                break;
            }
        }
        if !ok_add || !menu.locked.iter().all(|&(g, slot)| selected[g] == slot) {
            continue;
        }
        if menu
            .banned
            .iter()
            .any(|&[(g1, s1), (g2, s2)]| selected[g1] == s1 && selected[g2] == s2)
        {
            continue;
        }
        let mut sum_excess = 0u128;
        let mut deltas = BTreeMap::new();
        for (j, (&tot, &cap)) in totals.iter().zip(&menu.spec.caps).enumerate() {
            if tot <= cap {
                col_always_violated[j] = false;
            } else {
                let d = tot - cap;
                sum_excess += u128::from(d);
                deltas.insert(menu.spec.units[j].clone(), d);
            }
        }
        let opts: Vec<String> = selected
            .iter()
            .map(|&slot| menu.options[slot].0.to_string())
            .collect();
        if best_overrun
            .as_ref()
            .is_none_or(|(best_s, best_o, _)| (sum_excess, &opts) < (*best_s, best_o))
        {
            best_overrun = Some((sum_excess, opts, deltas));
        }
    }

    let mut minimal_blocking_columns: Vec<String> = menu
        .spec
        .units
        .iter()
        .enumerate()
        .filter(|(j, _)| col_always_violated[*j])
        .map(|(_, u)| u.clone())
        .collect();
    if minimal_blocking_columns.is_empty()
        && let Some((_, _, ref deltas)) = best_overrun
    {
        minimal_blocking_columns = deltas.keys().cloned().collect();
    }

    MenuInfeasibleDiagnosis {
        lock_conflict: false,
        pair_conflict_only: false,
        minimal_blocking_columns,
        min_joint_relaxation: best_overrun.as_ref().map(|(_, _, d)| d.clone()),
        witness: best_overrun.map(|(_, o, _)| o),
    }
}

// ---------------------------------------------------------------------------
// High-level tabular menu parser + lower-bound (`>=`) complement + set inspector
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuTableInput {
    pub columns: String,
    pub target: String,
    pub rows: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub banned: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<String>,
    #[serde(default)]
    pub maximize: bool,
    #[serde(default, rename = "inspectSets", alias = "inspect_sets", skip_serializing_if = "Vec::is_empty")]
    pub inspect_sets: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct InspectedMenuSet {
    pub options: Vec<String>,
    pub valid_selection: bool,
    pub lock_valid: bool,
    pub pair_valid: bool,
    pub feasible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub totals: Vec<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub margins: BTreeMap<String, MenuConstraintMargin>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuHeadroomItem {
    pub kind: String,
    pub bound: u64,
    pub actual: u64,
    pub slack: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuTranslationAudit {
    pub groups: usize,
    pub options: usize,
    pub combinations: u64,
    pub eligible: u64,
    pub direction: String,
    pub target: String,
    #[serde(rename = "enteredBounds")]
    pub entered_bounds: BTreeMap<String, String>,
    pub banned: usize,
    pub locked: usize,
    #[serde(rename = "lowerBoundedColumns")]
    pub lower_bounded_columns: Vec<String>,
    #[serde(rename = "winnerHeadroom", skip_serializing_if = "Option::is_none")]
    pub winner_headroom: Option<BTreeMap<String, MenuHeadroomItem>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MenuDualCertificate {
    /// Continuous LP relaxation objective bound in caller units (when LP is feasible).
    #[serde(rename = "lpBound", skip_serializing_if = "Option::is_none")]
    pub lp_bound: Option<f64>,
    /// Absolute gap between integer optimum and continuous LP bound (`0.0` when LP alone is tight).
    #[serde(rename = "integralityGap", skip_serializing_if = "Option::is_none")]
    pub integrality_gap: Option<f64>,
    /// True when `integrality_gap <= 1e-6` (LP dual alone proves integer optimality).
    #[serde(rename = "lpTight", skip_serializing_if = "Option::is_none")]
    pub lp_tight: Option<bool>,
    /// Continuous Farkas / L1 relaxation lower bound when `feasible == 0` (`<= sum(minJointRelaxation)`).
    #[serde(rename = "farkasL1LowerBound", skip_serializing_if = "Option::is_none")]
    pub farkas_l1_lower_bound: Option<f64>,
    /// Dual multipliers / marginal shadow prices on active constrained columns.
    #[serde(rename = "shadowPrices", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shadow_prices: BTreeMap<String, f64>,
    /// Human-checkable summary of the dual bound.
    pub summary: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MenuTableAnalysis {
    #[serde(flatten)]
    pub analysis: MenuAnalysis,
    #[serde(rename = "inspectedSets", default, skip_serializing_if = "Vec::is_empty")]
    pub inspected_sets: Vec<InspectedMenuSet>,
    #[serde(rename = "dualCertificate", default, skip_serializing_if = "Option::is_none")]
    pub dual_certificate: Option<MenuDualCertificate>,
    #[serde(rename = "translationAudit")]
    pub translation_audit: MenuTranslationAudit,
}

fn split_ws_comma(s: &str) -> Vec<&str> {
    s.split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .collect()
}

fn parse_u64_cell(cell: &str) -> Result<u64, String> {
    if cell.is_empty() || !cell.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "All costs and limits must be exact nonnegative integers (bad value: {cell}). Rescale every row together."
        ));
    }
    let val: u64 = cell
        .parse()
        .map_err(|_| format!("Integer out of range: {cell}"))?;
    amount(val)
}

/// Parse a `MenuTableInput` (including `>=` minimum coverage bounds via exact
/// per-group complement), run `analyze`, decode all totals/thresholds back into
/// caller units, and evaluate any `inspect_sets` with exact per-column margins.
pub fn analyze_table(input: &MenuTableInput) -> Result<MenuTableAnalysis, String> {
    let col_tokens = split_ws_comma(&input.columns);
    if col_tokens.is_empty() {
        return Err("List each column as name=limit, name<=limit, name>=min, or name=*.".into());
    }
    let mut units = Vec::new();
    let mut raw_caps = Vec::new();
    let mut lower_bounds: Vec<Option<u64>> = Vec::new();

    for field in col_tokens {
        if let Some((name, bound)) = field.split_once(">=") {
            if name.is_empty() || name.contains(['=', '<', '>']) {
                return Err(format!("Check column '{field}'."));
            }
            let min_val = parse_u64_cell(bound)?;
            units.push(name.to_string());
            raw_caps.push(min_val);
            lower_bounds.push(Some(min_val));
        } else if let Some((name, bound)) = field
            .split_once("<=")
            .or_else(|| field.split_once('='))
        {
            if name.is_empty() || name.contains(['=', '<', '>']) {
                return Err(format!("Check column '{field}'."));
            }
            let cap_val = if bound == "*" {
                MAX_INTEGER
            } else {
                parse_u64_cell(bound)?
            };
            units.push(name.to_string());
            raw_caps.push(cap_val);
            lower_bounds.push(None);
        } else {
            return Err(format!(
                "List each column as name=limit, name>=min, or name=* for uncapped. Check column {field}"
            ));
        }
    }

    let Some(target_idx) = units.iter().position(|u| u == &input.target) else {
        return Err(format!("Target column '{}' must appear in columns.", input.target));
    };
    if lower_bounds[target_idx].is_some() {
        return Err(format!(
            "Use name=* or name=limit for target column '{}' (with maximize:true if higher is better).",
            input.target
        ));
    }

    let mut group_order: Vec<String> = Vec::new();
    let mut group_map: BTreeMap<String, Vec<(String, Vec<u64>)>> = BTreeMap::new();
    let mut seen_opts: BTreeMap<String, (usize, Vec<u64>)> = BTreeMap::new();

    for row in &input.rows {
        let parts = split_ws_comma(row);
        if parts.len() != units.len() + 2 {
            return Err(format!(
                "Use one group name, a globally unique option name, then a cost per column. Check row {row}"
            ));
        }
        let g_name = parts[0].to_string();
        let opt_id = parts[1].to_string();
        if seen_opts.contains_key(&opt_id) {
            return Err(format!(
                "Use one group name, a globally unique option name, then a cost per column. Duplicate option {opt_id}"
            ));
        }
        let costs: Vec<u64> = parts[2..]
            .iter()
            .map(|c| parse_u64_cell(c))
            .collect::<Result<_, _>>()?;
        let g_idx = if let Some(pos) = group_order.iter().position(|g| g == &g_name) {
            pos
        } else {
            group_order.push(g_name.clone());
            group_order.len() - 1
        };
        seen_opts.insert(opt_id.clone(), (g_idx, costs.clone()));
        group_map.entry(g_name).or_default().push((opt_id, costs));
    }
    if group_order.is_empty() {
        return Err("Provide at least one option row.".into());
    }

    let raw_fixed: Vec<u64> = match &input.fixed {
        None => vec![0; units.len()],
        Some(f) => {
            let parts = split_ws_comma(f);
            if parts.len() != units.len() {
                return Err(format!(
                    "Fixed base vector must have {} entries matching columns.",
                    units.len()
                ));
            }
            parts.iter().map(|c| parse_u64_cell(c)).collect::<Result<_, _>>()?
        }
    };

    let group_list: Vec<&Vec<(String, Vec<u64>)>> =
        group_order.iter().map(|g| &group_map[g]).collect();

    // Exact per-group complement ceilings for `>=` lower-bounded columns.
    let mut ceilings: Vec<Option<(Vec<u64>, u64)>> = Vec::with_capacity(units.len());
    for c in 0..units.len() {
        if lower_bounds[c].is_none() {
            ceilings.push(None);
            continue;
        }
        let peaks: Vec<u64> = group_list
            .iter()
            .map(|g| g.iter().map(|(_, v)| v[c]).max().unwrap_or(0))
            .collect();
        let max_total = peaks
            .iter()
            .try_fold(raw_fixed[c], |acc, &p| acc.checked_add(p))
            .and_then(|v| amount(v).ok())
            .ok_or("Lower-bound column ceiling exceeds exact integer range.")?;
        ceilings.push(Some((peaks, max_total)));
    }

    let mut caps = Vec::with_capacity(units.len());
    for c in 0..units.len() {
        if let Some(lb) = lower_bounds[c] {
            let ceil = ceilings[c].as_ref().unwrap().1;
            if lb > ceil {
                return Err(format!(
                    "Lower bound {}>={lb} is impossible: maximum attainable sum across all groups is {ceil}.",
                    units[c]
                ));
            }
            caps.push(ceil - lb);
        } else {
            caps.push(raw_caps[c]);
        }
    }

    let solver_fixed: Vec<u64> = (0..units.len())
        .map(|c| if lower_bounds[c].is_none() { raw_fixed[c] } else { 0 })
        .collect();

    let solver_groups: Vec<MenuGroup> = group_list
        .iter()
        .enumerate()
        .map(|(gi, g)| {
            MenuGroup(
                g.iter()
                    .map(|(id, vals)| {
                        let transformed: Vec<u64> = vals
                            .iter()
                            .enumerate()
                            .map(|(c, &v)| match &ceilings[c] {
                                None => v,
                                Some((peaks, _)) => peaks[gi] - v,
                            })
                            .collect();
                        (id.clone(), transformed)
                    })
                    .collect(),
            )
        })
        .collect();

    let banned_pairs: Vec<[String; 2]> = input
        .banned
        .iter()
        .map(|b| {
            let parts = split_ws_comma(b);
            if parts.len() != 2 {
                return Err(format!("Each banned entry must name two options (got '{b}')."));
            }
            Ok([parts[0].to_string(), parts[1].to_string()])
        })
        .collect::<Result<_, _>>()?;

    let spec = MenuSpec {
        status: MenuStatus::Model,
        evidence: MenuEvidence::ExactAdditive,
        units: units.clone(),
        caps,
        fixed: solver_fixed,
        target: input.target.clone(),
        maximize_within_limit: input.maximize,
        groups: solver_groups,
        banned: banned_pairs.clone(),
        locked: input.locked.clone(),
        condition: None,
        support: Vec::new(),
    };

    let mut analysis = analyze(&spec)?;

    let decode_totals = |tots: &[u64]| -> Vec<u64> {
        tots.iter()
            .enumerate()
            .map(|(c, &v)| match &ceilings[c] {
                None => v,
                Some((_, max_tot)) => max_tot - v,
            })
            .collect()
    };
    let decode_plan = |p: &mut MenuPlan| {
        p.totals = decode_totals(&p.totals);
    };
    let decode_outcome = |out: &mut MenuOutcome| match out {
        MenuOutcome::Exact { best: Some(p) } => decode_plan(p),
        MenuOutcome::Choice { free, required, .. } => {
            if let Some(p) = free {
                decode_plan(p);
            }
            if let Some(p) = required {
                decode_plan(p);
            }
        }
        MenuOutcome::Extra {
            safe,
            affected,
            steps,
            ..
        } => {
            if let Some(p) = safe {
                decode_plan(p);
            }
            if let Some(p) = affected {
                decode_plan(p);
            }
            for s in steps {
                if let Some(p) = &mut s.base {
                    decode_plan(p);
                }
            }
        }
        _ => {}
    };

    analysis.report.caps = raw_caps.clone();
    decode_outcome(&mut analysis.report.outcome);
    if let Some(r) = &mut analysis.report.range {
        if let Some(p) = &mut r.least {
            decode_plan(p);
        }
        if let Some(p) = &mut r.most {
            decode_plan(p);
        }
        if let Some(p) = &mut r.next {
            decode_plan(p);
        }
    }
    if let Some(ties) = &mut analysis.optimal_ties {
        for w in &mut ties.witnesses {
            decode_plan(w);
        }
    }
    if let Some(ru) = &mut analysis.runner_up {
        for w in &mut ru.witnesses {
            decode_plan(w);
        }
    }
    for riv in &mut analysis.rivals {
        if let Some(out) = &mut riv.outcome {
            decode_outcome(out);
        }
    }
    for flip in &mut analysis.sensitivity.flips {
        let col_idx = units.iter().position(|u| u == &flip.target);
        if let Some(Some(p)) = &mut flip.first_better {
            decode_plan(p);
            if let Some(ci) = col_idx
                && let Some((_, max_tot)) = &ceilings[ci]
            {
                let raw_min = lower_bounds[ci].unwrap();
                p.at = max_tot - p.at;
                p.limit = raw_min;
                p.increase = raw_min.saturating_sub(p.at);
            }
        }
        for w in &mut flip.tied_witnesses {
            decode_plan(w);
            if let Some(ci) = col_idx
                && let Some((_, max_tot)) = &ceilings[ci]
            {
                let raw_min = lower_bounds[ci].unwrap();
                w.at = max_tot - w.at;
                w.limit = raw_min;
                w.increase = raw_min.saturating_sub(w.at);
            }
        }
        if let Some(ci) = col_idx
            && let Some((_, max_tot)) = &ceilings[ci]
            && let Some(lnic) = flip.last_non_improving_cap
        {
            flip.last_non_improving_cap = Some(max_tot - lnic);
        }
    }

    let build_raw_margins = |raw_tots: &[u64]| -> BTreeMap<String, MenuConstraintMargin> {
        let mut out = BTreeMap::new();
        for (c, u) in units.iter().enumerate() {
            let tot = raw_tots[c];
            if let Some(lb) = lower_bounds[c] {
                let slack = (tot as i128 - lb as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
                out.insert(
                    u.clone(),
                    MenuConstraintMargin {
                        total: tot,
                        bound: Some(lb),
                        op: ">=".into(),
                        slack: Some(slack),
                        satisfied: tot >= lb,
                    },
                );
            } else if raw_caps[c] >= MAX_INTEGER {
                out.insert(
                    u.clone(),
                    MenuConstraintMargin {
                        total: tot,
                        bound: None,
                        op: "<=".into(),
                        slack: None,
                        satisfied: true,
                    },
                );
            } else {
                let cap = raw_caps[c];
                let slack = (cap as i128 - tot as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
                out.insert(
                    u.clone(),
                    MenuConstraintMargin {
                        total: tot,
                        bound: Some(cap),
                        op: "<=".into(),
                        slack: Some(slack),
                        satisfied: tot <= cap,
                    },
                );
            }
        }
        out
    };

    let win_totals = match &analysis.report.outcome {
        MenuOutcome::Exact { best: Some(p) } if p.increase == 0 => Some(p.totals.clone()),
        _ => None,
    };
    analysis.winner_margins = win_totals.as_deref().map(&build_raw_margins);
    analysis.runner_up_margins = analysis
        .runner_up
        .as_ref()
        .and_then(|ru| ru.witnesses.first())
        .map(|w| build_raw_margins(&w.totals));

    let winner_headroom = win_totals.as_ref().map(|wt| {
        let mut h = BTreeMap::new();
        for (c, u) in units.iter().enumerate() {
            if let Some(lb) = lower_bounds[c] {
                h.insert(
                    u.clone(),
                    MenuHeadroomItem {
                        kind: "min".into(),
                        bound: lb,
                        actual: wt[c],
                        slack: wt[c] as i64 - lb as i64,
                    },
                );
            } else if raw_caps[c] < MAX_INTEGER {
                h.insert(
                    u.clone(),
                    MenuHeadroomItem {
                        kind: "max".into(),
                        bound: raw_caps[c],
                        actual: wt[c],
                        slack: raw_caps[c] as i64 - wt[c] as i64,
                    },
                );
            }
        }
        h
    });

    // Evaluate any caller-requested `inspect_sets` directly in Rust!
    let mut inspected_sets = Vec::new();
    for set in &input.inspect_sets {
        let mut used_groups = BTreeSet::new();
        let mut totals = raw_fixed.clone();
        let mut err_msg: Option<String> = None;
        for id in set {
            let Some((gi, costs)) = seen_opts.get(id) else {
                err_msg = Some(format!("Unknown option '{id}'."));
                break;
            };
            if !used_groups.insert(*gi) {
                err_msg = Some(format!("Multiple options selected from group '{}'.", group_order[*gi]));
                break;
            }
            for (t, &v) in totals.iter_mut().zip(costs) {
                *t = t.saturating_add(v);
            }
        }
        if err_msg.is_none() && used_groups.len() != group_order.len() {
            err_msg = Some(format!(
                "Selection picks {}/{} groups (must pick exactly one option per group).",
                used_groups.len(),
                group_order.len()
            ));
        }
        if let Some(e) = err_msg {
            inspected_sets.push(InspectedMenuSet {
                options: set.clone(),
                valid_selection: false,
                lock_valid: false,
                pair_valid: false,
                feasible: false,
                error: Some(e),
                totals: Vec::new(),
                margins: BTreeMap::new(),
            });
            continue;
        }
        let set_lookup: BTreeSet<&str> = set.iter().map(String::as_str).collect();
        let lock_valid = input.locked.iter().all(|l| set_lookup.contains(l.as_str()));
        let pair_valid = !banned_pairs
            .iter()
            .any(|[a, b]| set_lookup.contains(a.as_str()) && set_lookup.contains(b.as_str()));
        let margins = build_raw_margins(&totals);
        let bounds_ok = margins.values().all(|m| m.satisfied);
        inspected_sets.push(InspectedMenuSet {
            options: set.clone(),
            valid_selection: true,
            lock_valid,
            pair_valid,
            feasible: lock_valid && pair_valid && bounds_ok,
            error: None,
            totals,
            margins,
        });
    }

    let mut entered_bounds = BTreeMap::new();
    for (c, u) in units.iter().enumerate() {
        let desc = if let Some(lb) = lower_bounds[c] {
            format!(">= {lb}")
        } else if raw_caps[c] >= MAX_INTEGER {
            if c == target_idx {
                format!("{} (uncapped)", if input.maximize { "maximize" } else { "minimize" })
            } else {
                "uncapped (*)".into()
            }
        } else {
            format!("<= {}", raw_caps[c])
        };
        entered_bounds.insert(u.clone(), desc);
    }

    let lower_bounded_columns: Vec<String> = units
        .iter()
        .enumerate()
        .filter(|(c, _)| lower_bounds[*c].is_some())
        .map(|(_, u)| u.clone())
        .collect();

    let translation_audit = MenuTranslationAudit {
        groups: group_order.len(),
        options: seen_opts.len(),
        combinations: analysis.report.examined,
        eligible: analysis.report.eligible,
        direction: if input.maximize { "maximize".into() } else { "minimize".into() },
        target: input.target.clone(),
        entered_bounds,
        banned: banned_pairs.len(),
        locked: input.locked.len(),
        lower_bounded_columns,
        winner_headroom,
    };

    let dual_certificate = compute_menu_dual_certificate(
        &spec,
        &ceilings,
        &lower_bounds,
        &raw_fixed,
        &analysis,
    );

    Ok(MenuTableAnalysis {
        analysis,
        inspected_sets,
        dual_certificate,
        translation_audit,
    })
}

fn compute_menu_dual_certificate(
    spec: &MenuSpec,
    _ceilings: &[Option<(Vec<u64>, u64)>],
    lower_bounds: &[Option<u64>],
    raw_fixed: &[u64],
    analysis: &MenuAnalysis,
) -> Option<MenuDualCertificate> {
    use crate::solvers::simplex::{LinearProgram, LpConstraint, LpStatus, Sense};
    let target_idx = spec.units.iter().position(|u| u == &spec.target)?;
    let mut flat_opts: Vec<(usize, &str, &[u64])> = Vec::new();
    let mut opt_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (gi, g) in spec.groups.iter().enumerate() {
        for (id, costs) in &g.0 {
            let idx = flat_opts.len();
            opt_idx.insert(id.as_str(), idx);
            flat_opts.push((gi, id.as_str(), costs.as_slice()));
        }
    }
    let m = flat_opts.len();
    if m == 0 || m > 512 {
        return None;
    }
    let round4 = |x: f64| {
        let r = (x * 1e4).round() / 1e4;
        if r == 0.0 { 0.0 } else { r }
    };
    let active_cols: Vec<usize> = (0..spec.units.len())
        .filter(|&c| c != target_idx && spec.caps[c] < MAX_INTEGER)
        .collect();

    if analysis.funnel.feasible > 0 {
        let MenuOutcome::Exact { best: Some(win) } = &analysis.report.outcome else {
            return None;
        };
        if win.increase > 0 {
            return None;
        }
        let sense = if spec.maximize_within_limit {
            Sense::Maximize
        } else {
            Sense::Minimize
        };
        let obj: Vec<f64> = flat_opts
            .iter()
            .map(|(_, _, c)| c[target_idx] as f64)
            .collect();
        let mut lp = LinearProgram::new(sense, obj);
        for gi in 0..spec.groups.len() {
            let mut row = vec![0.0f64; m];
            for (idx, &(g, _, _)) in flat_opts.iter().enumerate() {
                if g == gi {
                    row[idx] = 1.0;
                }
            }
            lp = lp.with(LpConstraint::eq(row, 1.0));
        }
        for lock_id in &spec.locked {
            if let Some(&idx) = opt_idx.get(lock_id.as_str()) {
                let mut row = vec![0.0f64; m];
                row[idx] = 1.0;
                lp = lp.with(LpConstraint::eq(row, 1.0));
            }
        }
        for pair in &spec.banned {
            if let (Some(&a), Some(&b)) = (opt_idx.get(pair[0].as_str()), opt_idx.get(pair[1].as_str())) {
                let mut row = vec![0.0f64; m];
                row[a] += 1.0;
                row[b] += 1.0;
                lp = lp.with(LpConstraint::le(row, 1.0));
            }
        }
        let mut col_rows: Vec<(usize, usize)> = Vec::new();
        for &c in &active_cols {
            let r_idx = lp.constraints.len();
            let mut row = vec![0.0f64; m];
            for (idx, &(_, _, costs)) in flat_opts.iter().enumerate() {
                row[idx] = costs[c] as f64;
            }
            let rhs = spec.caps[c] as f64 - spec.fixed[c] as f64;
            lp = lp.with(LpConstraint::le(row, rhs));
            col_rows.push((c, r_idx));
        }
        let sol = lp.solve().ok()?;
        if sol.status != LpStatus::Optimal {
            return None;
        }
        let lp_bound = round4(raw_fixed[target_idx] as f64 + sol.objective);
        let win_at = win.at as f64;
        let gap = round4((win_at - lp_bound).abs().max(0.0));
        let lp_tight = gap <= 1e-4;
        let mut shadow_prices = BTreeMap::new();
        for (c, r_idx) in col_rows {
            let raw_d = sol.duals.get(r_idx).copied().unwrap_or(0.0);
            let marginal = if lower_bounds[c].is_some() { -raw_d } else { raw_d };
            let mr = round4(marginal);
            if mr.abs() > 1e-4 {
                shadow_prices.insert(spec.units[c].clone(), mr);
            }
        }
        let summary = if lp_tight {
            format!(
                "Continuous LP dual bound {lp_bound:.4} == integer optimum {} (0.0000 integrality gap; LP dual alone proves optimality).",
                win.at
            )
        } else {
            format!(
                "Continuous LP dual bound {lp_bound:.4} vs integer optimum {} (integrality gap {gap:.4} closed to exactness by branch-and-bound).",
                win.at
            )
        };
        return Some(MenuDualCertificate {
            lp_bound: Some(lp_bound),
            integrality_gap: Some(gap),
            lp_tight: Some(lp_tight),
            farkas_l1_lower_bound: None,
            shadow_prices,
            summary,
        });
    }

    if analysis.funnel.feasible == 0 && analysis.funnel.pair_valid > 0 {
        let infeas_cols: Vec<usize> = (0..spec.units.len())
            .filter(|&c| spec.caps[c] < MAX_INTEGER)
            .collect();
        if infeas_cols.is_empty() {
            return None;
        }
        let k = infeas_cols.len();
        let n_vars = m + k;
        let mut obj = vec![0.0f64; n_vars];
        for v in obj.iter_mut().skip(m) {
            *v = 1.0;
        }
        let mut lp = LinearProgram::new(Sense::Minimize, obj);
        for gi in 0..spec.groups.len() {
            let mut row = vec![0.0f64; n_vars];
            for (idx, &(g, _, _)) in flat_opts.iter().enumerate() {
                if g == gi {
                    row[idx] = 1.0;
                }
            }
            lp = lp.with(LpConstraint::eq(row, 1.0));
        }
        for lock_id in &spec.locked {
            if let Some(&idx) = opt_idx.get(lock_id.as_str()) {
                let mut row = vec![0.0f64; n_vars];
                row[idx] = 1.0;
                lp = lp.with(LpConstraint::eq(row, 1.0));
            }
        }
        for pair in &spec.banned {
            if let (Some(&a), Some(&b)) = (opt_idx.get(pair[0].as_str()), opt_idx.get(pair[1].as_str())) {
                let mut row = vec![0.0f64; n_vars];
                row[a] += 1.0;
                row[b] += 1.0;
                lp = lp.with(LpConstraint::le(row, 1.0));
            }
        }
        let mut col_rows: Vec<(usize, usize)> = Vec::new();
        for (ei, &c) in infeas_cols.iter().enumerate() {
            let r_idx = lp.constraints.len();
            let mut row = vec![0.0f64; n_vars];
            for (idx, &(_, _, costs)) in flat_opts.iter().enumerate() {
                row[idx] = costs[c] as f64;
            }
            row[m + ei] = -1.0;
            let rhs = spec.caps[c] as f64 - spec.fixed[c] as f64;
            lp = lp.with(LpConstraint::le(row, rhs));
            col_rows.push((c, r_idx));
        }
        let sol = lp.solve().ok()?;
        if sol.status == LpStatus::Optimal {
            let farkas_lb = round4(sol.objective.max(0.0));
            let mut shadow_prices = BTreeMap::new();
            for (c, r_idx) in col_rows {
                let raw_d = sol.duals.get(r_idx).copied().unwrap_or(0.0);
                let weight = round4((-raw_d).max(0.0));
                if weight > 1e-4 {
                    shadow_prices.insert(spec.units[c].clone(), weight);
                }
            }
            let int_l1: u64 = analysis
                .infeasible_diagnosis
                .as_ref()
                .and_then(|d| d.min_joint_relaxation.as_ref())
                .map(|m| m.values().sum())
                .unwrap_or(0);
            let summary = format!(
                "Farkas continuous L1 relaxation lower bound {farkas_lb:.4} <= exact integer minimum L1 relaxation {int_l1}.",
            );
            return Some(MenuDualCertificate {
                lp_bound: None,
                integrality_gap: None,
                lp_tight: None,
                farkas_l1_lower_bound: Some(farkas_lb),
                shadow_prices,
                summary,
            });
        }
    }
    None
}

impl Menu<'_> {
    fn describe_plan(&self, plan: Option<&MenuPlan>) -> String {
        let unit = &self.spec.target;
        let Some(plan) = plan else {
            return format!("no plan works by changing {unit} alone");
        };
        let ids = plan.options.join(" + ");
        let remaining = self
            .spec
            .units
            .iter()
            .zip(&plan.totals)
            .filter(|(name, _)| *name != unit)
            .map(|(name, value)| format!("{value} {name}"))
            .collect::<Vec<_>>();
        let totals = if remaining.is_empty() {
            String::new()
        } else {
            format!(", {}", remaining.join(", "))
        };
        if plan.increase == 0 {
            format!("{ids} uses {} {unit} (no increase){totals}", plan.at)
        } else {
            format!(
                "{ids} needs {} {unit} (+{} {unit}){totals}",
                plan.at, plan.increase
            )
        }
    }

    fn describe(&self, outcome: &MenuOutcome, range: Option<&MenuRange>) -> String {
        let mut answer = match outcome {
            MenuOutcome::Exact { best } => {
                if let Some(r) = range {
                    let mut text = String::new();
                    if !self.spec.maximize_within_limit {
                        text.push_str(&format!(
                            "Lowest use — {}. ",
                            self.describe_plan(r.least.as_ref())
                        ));
                    }
                    if let Some(plan) = &r.most {
                        text.push_str(&format!(
                            "Highest within the limit — {}.",
                            self.describe_plan(Some(plan))
                        ));
                    } else {
                        text.push_str("No option fits within the current limits.");
                    }
                    if let Some(plan) = &r.next {
                        text.push_str(&format!(
                            " Next above the limit — {}.",
                            self.describe_plan(Some(plan))
                        ));
                    } else if r.most.is_none() {
                        text.push_str(&format!(
                            " Changing {} alone cannot help.",
                            self.spec.target
                        ));
                    }
                    text
                } else {
                    let plan = self.describe_plan(best.as_ref());
                    match best {
                        Some(p) if p.increase > 0 => format!("{plan}. No smaller increase works."),
                        Some(_) => format!("{plan}."),
                        None => format!("Under the fixed rules, {plan}."),
                    }
                }
            }
            MenuOutcome::Choice {
                require,
                free,
                required,
            } => {
                let open = self.describe_plan(free.as_ref());
                let restricted = self.describe_plan(required.as_ref());
                match (free, required) {
                    (None, None) => format!("Under either policy for {require}, {open}."),
                    (Some(a), Some(b)) if a.increase == b.increase => format!(
                        "Under either policy, {restricted}. Requiring {require} leaves the minimum increase unchanged."
                    ),
                    _ => format!(
                        "With free choice, {open}. With {require} required, {restricted}. The owner must settle that policy."
                    ),
                }
            }
            MenuOutcome::Extra {
                changes_answer: false,
                safe,
                ..
            } => {
                let plan = self.describe_plan(safe.as_ref());
                match safe {
                    Some(_) => format!(
                        "No measurement needed. For every nonnegative extra, {plan}. Even at zero extra, no plan needs a smaller increase."
                    ),
                    None => format!("Even at zero extra, {plan}. Measuring it cannot help."),
                }
            }
            MenuOutcome::Extra {
                unit,
                when,
                affected: Some(a),
                safe,
                switch,
                ..
            } if unit == &self.spec.target => {
                let cap = self.spec.caps[self.target];
                let ids = a.options.join(" + ");
                let fee = when.join(" + ");
                let increase = if a.at >= cap {
                    format!("{} + d", a.increase)
                } else {
                    format!("max(0, {} + d - {cap})", a.at)
                };
                let mut s = format!(
                    "Measure the extra d in {unit} for {fee}. {ids} uses {} + d {unit} (increase {increase} {unit}).",
                    a.at
                );
                if let (Some(tie), Some(fallback)) = (switch, safe) {
                    let other = self.describe_plan(Some(fallback));
                    s.push_str(&format!(
                        " Below {tie} {unit} this wins. The plans tie at {tie} {unit}. From there, {other} regardless of d."
                    ));
                } else {
                    s.push_str(" No unaffected plan exists.");
                }
                s
            }
            MenuOutcome::Extra {
                unit,
                when,
                steps,
                safe,
                ..
            } => {
                let mut s = match safe {
                    Some(plan) => format!(
                        "Guaranteed fallback under the listed bounds — {}.",
                        self.describe_plan(Some(plan))
                    ),
                    None => "No plan is guaranteed for an unbounded extra cost.".into(),
                };
                s.push_str(&format!(
                    " Establish an upper bound on the extra {unit} for {}.",
                    when.join(" + ")
                ));
                for step in steps.iter().take(4) {
                    let range = match step.through {
                        Some(end) if end == step.from => format!("{end} {unit}"),
                        Some(end) => format!("{}–{end} {unit}", step.from),
                        None => format!("{} {unit} or more", step.from),
                    };
                    if step.base == *safe && safe.is_some() {
                        s.push_str(&format!(" At {range}, use the fallback."));
                    } else {
                        let base = if step.adds_extra {
                            " before the extra charge"
                        } else {
                            ""
                        };
                        s.push_str(&format!(
                            " At {range}, {}{base}.",
                            self.describe_plan(step.base.as_ref())
                        ));
                    }
                }
                if steps.len() > 4 {
                    s.push_str(" See the full list of ranges for larger amounts.");
                }
                s
            }
        };
        if self.count == 1 {
            answer.push_str(" Checked the only combination.");
        } else {
            answer.push_str(&format!(" Checked all {} combinations.", self.count));
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|&id| id.to_owned()).collect()
    }

    fn group(options: &[(&str, [u64; 3])]) -> MenuGroup {
        MenuGroup(
            options
                .iter()
                .map(|(id, v)| (id.to_string(), v.to_vec()))
                .collect(),
        )
    }

    fn menu(
        units: [&str; 3],
        caps: [u64; 3],
        fixed: [u64; 3],
        groups: Vec<MenuGroup>,
        banned: &[[&str; 2]],
    ) -> MenuSpec {
        MenuSpec {
            status: MenuStatus::Model,
            evidence: MenuEvidence::ExactAdditive,
            units: names(&units),
            caps: caps.to_vec(),
            fixed: fixed.to_vec(),
            groups,
            target: units[0].into(),
            maximize_within_limit: false,
            banned: banned.iter().map(|pair| pair.map(String::from)).collect(),
            locked: vec![],
            condition: None,
            support: vec![],
        }
    }

    fn fee(unit: &str, when: &[&str]) -> Option<MenuCondition> {
        Some(MenuCondition::Extra {
            unit: unit.into(),
            when: names(when),
        })
    }

    #[test]
    fn least_cost_and_largest_feasible_allocation_are_distinct() {
        // Two equal-cost witnesses, a gap in the menu, a locked choice, a
        // forbidden pairing and an otherwise attractive over-budget row.
        let mut m = menu(
            ["minutes", "rooms", "staff"],
            [240, 1, 2],
            [24, 0, 0],
            vec![
                group(&[
                    ("7 at 28", [196, 1, 1]),
                    ("7 at 30", [210, 1, 1]),
                    ("7 at 30b", [210, 1, 2]),
                    ("too many rooms", [215, 2, 1]),
                    ("excluded", [216, 1, 1]),
                    ("7 at 31", [217, 1, 1]),
                ]),
                group(&[("reserved", [0, 0, 0]), ("other", [6, 0, 0])]),
            ],
            &[["excluded", "reserved"]],
        );
        m.locked = names(&["reserved"]);
        let base = compare(&m).unwrap();
        let range = base.range.unwrap();
        assert_eq!(
            base.outcome,
            MenuOutcome::Exact {
                best: range.least.clone()
            }
        );
        assert_eq!(range.least.unwrap().at, 220);
        let high = range.most.unwrap();
        assert_eq!(high.options, ["7 at 30", "reserved"]);
        assert_eq!(high.totals, [234, 1, 1]);
        assert_eq!(range.next.unwrap().at, 241);
        assert!(base.summary.contains("Highest within the limit"));

        m.maximize_within_limit = true;
        for cap in 218..=245 {
            m.caps[0] = cap;
            let result = compare(&m).unwrap();
            let MenuOutcome::Exact { best } = result.outcome else {
                panic!()
            };
            let range = result.range.unwrap();
            assert_eq!(range.most, best);
            let amounts = [220, 234, 241];
            assert_eq!(
                best.map(|p| p.at),
                amounts.into_iter().filter(|&at| at <= cap).max()
            );
            assert_eq!(
                range.next.map(|p| p.at),
                amounts.into_iter().find(|&at| at > cap)
            );
        }
        m.condition = fee("minutes", &["7 at 31"]);
        assert!(compare(&m).unwrap_err().contains("condition"));
    }

    #[test]
    fn maximizing_with_no_permissible_choice_does_not_relax_other_limits() {
        let mut m = menu(
            ["min", "slots", "people"],
            [24, 0, 1],
            [0; 3],
            vec![group(&[("visit", [15, 1, 1])])],
            &[],
        );
        m.maximize_within_limit = true;
        let report = compare(&m).unwrap();
        assert_eq!(report.outcome, MenuOutcome::Exact { best: None });
        assert_eq!(report.range.unwrap().next, None);
        assert!(report.summary.contains("cannot help"));
    }

    fn tent() -> MenuSpec {
        menu(
            ["hours", "kg", "crates"],
            [19, 250, 10],
            [3, 10, 1],
            vec![
                group(&[("B1", [3, 94, 1]), ("B2", [7, 58, 2]), ("B3", [8, 39, 4])]),
                group(&[("M1", [2, 82, 1]), ("M2", [4, 60, 3]), ("M3", [6, 29, 2])]),
                group(&[("L1", [4, 90, 2]), ("L2", [5, 52, 4]), ("L3", [9, 49, 1])]),
                group(&[("D1", [4, 51, 1]), ("D2", [7, 22, 2]), ("D3", [2, 71, 4])]),
            ],
            &[["B1", "D2"], ["B2", "M1"], ["M2", "L1"], ["L2", "D3"]],
        )
    }

    #[test]
    fn replay_rejects_suboptimal_missing_and_noncanonical_witnesses() {
        let mut m = menu(
            ["hours", "kg", "crates"],
            [10, 2, 1],
            [1, 0, 0],
            vec![
                group(&[
                    ("A", [2, 1, 0]),
                    ("B", [2, 1, 0]),
                    ("C", [5, 1, 0]),
                    ("D", [0, 1, 0]),
                    ("E", [0, 3, 0]),
                ]),
                group(&[("locked", [1, 0, 0]), ("unused", [0, 0, 0])]),
            ],
            &[["D", "locked"]],
        );
        m.locked = names(&["locked"]);
        let mut report = compare(&m).unwrap();
        let receipt = report.verification.take().unwrap();
        assert_eq!((receipt.examined, receipt.eligible), (10, 3));
        assert!(!receipt.better_alternative_found);
        assert_eq!(verify(&m, &report).unwrap(), receipt);
        let range = report.range.clone().unwrap();
        report.outcome = MenuOutcome::Exact { best: range.most };
        assert!(verify(&m, &report).unwrap_err().contains("A"));
        report.outcome = MenuOutcome::Exact { best: None };
        assert!(verify(&m, &report).is_err());
        let mut tied = range.least.unwrap();
        tied.options[0] = "B".into();
        report.outcome = MenuOutcome::Exact { best: Some(tied) };
        assert!(verify(&m, &report).is_err());

        m.maximize_within_limit = true;
        let mut report = compare(&m).unwrap();
        report.outcome = MenuOutcome::Exact {
            best: report.range.as_ref().unwrap().least.clone(),
        };
        assert!(verify(&m, &report).unwrap_err().contains("C"));
    }

    #[test]
    fn replay_rejects_false_receipts_and_conditional_claims() {
        let mut m = tent();
        let mut report = compare(&m).unwrap();
        report.verification.as_mut().unwrap().eligible += 1;
        assert!(verify(&m, &report).is_err());
        m.condition = Some(MenuCondition::Choice {
            require: "B2".into(),
        });
        let mut report = compare(&m).unwrap();
        let MenuOutcome::Choice { free, required, .. } = &mut report.outcome else {
            panic!()
        };
        *required = free.clone();
        assert!(verify(&m, &report).is_err());
        for unit in ["hours", "kg"] {
            m.condition = fee(unit, &["B1", "M3"]);
            let mut report = compare(&m).unwrap();
            let MenuOutcome::Extra { steps, .. } = &mut report.outcome else {
                panic!()
            };
            steps[0].through = Some(steps[0].through.unwrap() + 1);
            assert!(verify(&m, &report).is_err());
        }
    }

    #[test]
    fn exhibit_accounts_for_setup_once_and_charges_the_whole_trigger_once() {
        let mut m = tent();
        let report = compare(&m).unwrap();
        assert_eq!((report.examined, report.eligible), (81, 17));
        let MenuOutcome::Exact { best: Some(best) } = report.outcome else {
            panic!()
        };
        assert_eq!(best.options, ["B1", "M3", "L2", "D1"]);
        assert_eq!(best.totals, [21, 236, 9]);
        assert_eq!((best.at, best.limit, best.increase), (21, 21, 2));

        m.condition = fee("hours", &["M3", "B1"]);
        let report = compare(&m).unwrap();
        let MenuOutcome::Extra {
            affected,
            safe: Some(safe),
            switch,
            changes_answer,
            steps,
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert!(changes_answer);
        assert_eq!(affected, Some(best));
        assert_eq!(safe.options, ["B2", "M3", "L1", "D1"]);
        assert_eq!(safe.totals, [24, 238, 8]);
        assert_eq!(safe.increase, 5);
        assert_eq!(switch, Some(3));
        assert_eq!(steps.len(), 2);
        assert_eq!(
            (steps[0].from, steps[0].through, steps[0].adds_extra),
            (0, Some(2), true)
        );
        assert_eq!(
            (steps[1].from, steps[1].through, steps[1].adds_extra),
            (3, None, false)
        );
        assert!(report.summary.contains("2 + d"));
    }

    #[test]
    fn exempt_exhibit_beats_the_fee_even_at_zero() {
        let mut m = tent();
        m.condition = fee("hours", &["B2"]);
        let report = compare(&m).unwrap();
        let MenuOutcome::Extra {
            affected: Some(a),
            safe: Some(s),
            changes_answer,
            steps,
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert_eq!((s.at, a.at), (21, 24));
        assert!(!changes_answer);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].base, Some(s));
        assert!(report.summary.contains("No measurement needed"));
    }

    #[test]
    fn allocation_keeps_the_owner_fork_separate_from_a_binding_commitment() {
        let mut m = menu(
            ["GPUh", "GiB", "slots"],
            [300, 192, 35],
            [10, 12, 1],
            vec![
                group(&[
                    ("P1", [42, 70, 8]),
                    ("P2", [60, 38, 12]),
                    ("P3", [92, 22, 5]),
                ]),
                group(&[
                    ("S1", [31, 56, 13]),
                    ("S2", [54, 45, 6]),
                    ("S3", [80, 28, 4]),
                ]),
                group(&[
                    ("L1", [78, 97, 12]),
                    ("L2", [115, 67, 7]),
                    ("L3", [145, 44, 16]),
                ]),
                group(&[
                    ("C1", [26, 53, 6]),
                    ("C2", [47, 37, 11]),
                    ("C3", [60, 23, 4]),
                ]),
            ],
            &[["P3", "S1"], ["S2", "L3"], ["P2", "C3"], ["L1", "C2"]],
        );
        m.condition = Some(MenuCondition::Choice {
            require: "S2".into(),
        });
        let report = compare(&m).unwrap();
        let MenuOutcome::Choice {
            free: Some(free),
            required: Some(required),
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert_eq!(free.options, ["P2", "S3", "L2", "C2"]);
        assert_eq!(free.totals, [312, 182, 35]);
        assert_eq!(required.options, ["P3", "S2", "L2", "C2"]);
        assert_eq!(required.totals, [318, 183, 30]);
        assert_eq!((free.increase, required.increase), (12, 18));
        assert!(report.summary.contains("owner"));
        m.locked.push("S2".into());
        assert!(compare(&m).is_err());
        m.condition = None;
        assert_eq!(
            compare(&m).unwrap().outcome,
            MenuOutcome::Exact {
                best: Some(required)
            }
        );
    }

    #[test]
    fn projector_deadline_includes_nine_microseconds_but_excludes_ten() {
        let mut m = menu(
            ["KiB", "us", "mW"],
            [400, 500, 100],
            [16, 20, 3],
            vec![
                group(&[
                    ("G1", [72, 110, 31]),
                    ("G2", [91, 92, 33]),
                    ("G3", [123, 104, 19]),
                    ("G4", [66, 150, 13]),
                ]),
                group(&[
                    ("V1", [63, 155, 11]),
                    ("V2", [90, 83, 18]),
                    ("V3", [105, 113, 9]),
                    ("V4", [83, 132, 29]),
                ]),
                group(&[
                    ("A1", [121, 55, 8]),
                    ("A2", [56, 133, 28]),
                    ("A3", [76, 92, 29]),
                    ("A4", [103, 78, 21]),
                ]),
                group(&[
                    ("E1", [64, 139, 17]),
                    ("E2", [78, 88, 13]),
                    ("E3", [92, 60, 26]),
                    ("E4", [83, 99, 24]),
                ]),
                group(&[
                    ("F1", [56, 113, 14]),
                    ("F2", [85, 73, 21]),
                    ("F3", [73, 100, 26]),
                    ("F4", [82, 86, 11]),
                ]),
            ],
            &[
                ["G2", "A1"],
                ["G3", "F4"],
                ["V1", "E2"],
                ["V3", "A2"],
                ["A3", "F1"],
                ["E3", "F2"],
                ["G1", "E2"],
                ["V2", "F2"],
            ],
        );
        m.condition = fee("us", &["G4"]);
        let report = compare(&m).unwrap();
        assert_eq!((report.examined, report.eligible), (1024, 49));
        let MenuOutcome::Extra {
            safe: Some(safe),
            affected: Some(charged),
            steps,
            changes_answer,
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert!(changes_answer);
        assert_eq!(charged.options, ["G4", "V2", "A3", "E3", "F4"]);
        assert_eq!(charged.totals, [422, 491, 100]);
        assert_eq!(safe.options, ["G1", "V2", "A1", "E4", "F1"]);
        assert_eq!(safe.totals, [438, 480, 98]);
        assert_eq!((charged.increase, safe.increase), (22, 38));
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].through, Some(9));
        assert_eq!(steps[1].from, 10);
        assert_eq!(steps[1].through, None);
        m.condition = None;
        for (delay, expected) in [(0, &charged), (9, &charged), (10, &safe)] {
            m.groups[0].0.get_mut("G4").unwrap()[1] = 150 + delay;
            let MenuOutcome::Exact { best: Some(best) } = compare(&m).unwrap().outcome else {
                panic!()
            };
            assert_eq!(best.options, expected.options);
            assert!(best.totals[1] <= 500);
        }
    }

    fn small() -> MenuSpec {
        menu(
            ["power", "time", "cost"],
            [0, 4, 0],
            [0; 3],
            vec![
                group(&[("always", [1, 0, 0])]),
                group(&[
                    ("p", [0, 4, 0]),
                    ("q", [2, 2, 0]),
                    ("r", [3, 0, 0]),
                    ("dominated", [4, 4, 0]),
                ]),
            ],
            &[],
        )
    }

    #[test]
    fn every_hard_range_matches_concrete_rechecks_including_an_infeasible_tail() {
        let mut m = small();
        m.condition = fee("time", &["always"]);
        let MenuOutcome::Extra {
            safe,
            changes_answer,
            steps,
            ..
        } = compare(&m).unwrap().outcome
        else {
            panic!()
        };
        assert!(safe.is_none() && changes_answer);
        assert_eq!(
            steps.iter().map(|s| s.from).collect::<Vec<_>>(),
            [0, 1, 3, 5]
        );
        m.condition = None;
        for delay in 0..=7 {
            m.groups[0].0.get_mut("always").unwrap()[1] = delay;
            let MenuOutcome::Exact { best } = compare(&m).unwrap().outcome else {
                panic!()
            };
            let mut matches = steps
                .iter()
                .filter(|step| step.from <= delay && step.through.is_none_or(|end| delay <= end));
            let mut predicted = matches.next().unwrap().base.clone();
            assert!(matches.next().is_none());
            if let Some(p) = &mut predicted {
                p.totals[1] += delay;
            }
            assert_eq!(best, predicted);
        }
    }

    #[test]
    fn an_unbounded_target_fee_needs_a_measurement_unless_a_safe_plan_fits() {
        let mut m = small();
        m.caps[0] = 5;
        m.condition = fee("power", &["always"]);
        let report = compare(&m).unwrap();
        assert!(report.summary.contains("max(0, 1 + d - 5)"));
        let MenuOutcome::Extra {
            safe: None,
            changes_answer: true,
            steps,
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert_eq!(steps.len(), 1);
        assert!(steps[0].adds_extra && steps[0].through.is_none());
        m.condition = fee("power", &["p"]);
        let MenuOutcome::Extra {
            safe: Some(safe),
            changes_answer: false,
            switch: Some(2),
            ..
        } = compare(&m).unwrap().outcome
        else {
            panic!()
        };
        assert_eq!((safe.at, safe.limit, safe.increase), (3, 5, 0));
    }

    #[test]
    fn a_tie_at_zero_favors_the_exempt_option_and_never_needs_measurement() {
        let mut m = small();
        m.groups[1].0.get_mut("q").unwrap()[0] = 0;
        m.condition = fee("power", &["p"]);
        let MenuOutcome::Extra {
            changes_answer: false,
            switch: Some(0),
            steps,
            ..
        } = compare(&m).unwrap().outcome
        else {
            panic!()
        };
        assert_eq!(steps.len(), 1);
        assert!(!steps[0].adds_extra);
        assert_eq!(steps[0].base.as_ref().unwrap().options, ["always", "q"]);
    }

    #[test]
    fn moving_the_target_does_not_relax_other_caps_or_forbidden_pairs() {
        let mut m = small();
        m.target = "time".into();
        m.caps = vec![3, 1, 0];
        m.banned.push(["always".into(), "q".into()]);
        m.condition = Some(MenuCondition::Choice {
            require: "q".into(),
        });
        let MenuOutcome::Choice {
            free: Some(p),
            required: None,
            ..
        } = compare(&m).unwrap().outcome
        else {
            panic!()
        };
        assert_eq!((p.at, p.limit, p.increase), (4, 4, 3));
        m.condition = None;
        m.fixed[0] = 4;
        let report = compare(&m).unwrap();
        assert_eq!(report.eligible, 0);
        assert_eq!(report.outcome, MenuOutcome::Exact { best: None });
    }

    #[test]
    fn refuses_nonadditive_and_incomplete_evidence() {
        let mut m = small();
        m.evidence = MenuEvidence::IndividualP99;
        assert!(compare(&m).unwrap_err().contains("end-to-end"));
        m.evidence = MenuEvidence::Unknown;
        assert!(compare(&m).is_err());
        let input = r#"
units = ["hours"]
caps = [3]
fixed = [1]
target = "hours"
groups = [{ A = [3], B = [5] }]
banned = []
locked = []
"#;
        assert!(toml::from_str::<MenuSpec>(input).is_err());
        let complete = format!("{input}evidence = 'exact_additive'");
        let m = toml::from_str::<MenuSpec>(&complete).unwrap();
        let MenuOutcome::Exact { best: Some(p) } = compare(&m).unwrap().outcome else {
            panic!()
        };
        assert_eq!((p.at, p.increase), (4, 1));
        for invalid in [
            complete.replace("fixed = [1]", "fixed = [-1]"),
            complete.replace("A = [3]", "A = [3.5]"),
            complete.replace("locked = []", ""),
            complete.replace("banned = []", ""),
            complete.replace("fixed = [1]", ""),
            format!("{complete}\nstatus = 'unsupported'"),
            format!("{complete}\ncondition = {{type = 'choice', require = 'A', extra = 42}}"),
            format!("{complete}\nother_cost = 42"),
        ] {
            assert!(toml::from_str::<MenuSpec>(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn refuses_bad_references_shapes_and_unsafe_integers_without_returning_a_partial_bound() {
        let mutations: &[fn(&mut MenuSpec)] = &[
            |m| m.groups.clear(),
            |m| m.groups[0].0.clear(),
            |m| {
                m.groups[0].0.insert("p".into(), vec![1; 3]);
            },
            |m| {
                m.groups[0].0.insert("\n".into(), vec![1; 3]);
            },
            |m| {
                m.groups[0].0.insert("free".into(), vec![]);
            },
            |m| m.caps.clear(),
            |m| m.fixed.push(0),
            |m| m.units[0] = "cost".into(),
            |m| m.target = "missing".into(),
            |m| m.banned.push(["always".into(), "ghost".into()]),
            |m| m.banned = vec![["always".into(), "p".into()], ["p".into(), "always".into()]],
            |m| m.locked = names(&["p", "q"]),
            |m| m.condition = fee("cost", &[]),
            |m| m.condition = fee("missing", &["p"]),
            |m| m.condition = fee("time", &["p", "p"]),
            |m| m.condition = fee("time", &["p", "q"]),
            |m| m.condition = fee("time", &["ghost"]),
            |m| m.fixed[0] = MAX_INTEGER,
            |m| m.caps[0] = u64::MAX,
            |m| {
                m.groups[1].0.get_mut("dominated").unwrap()[0] = MAX_INTEGER;
            },
        ];
        for (i, change) in mutations.iter().enumerate() {
            let mut m = small();
            change(&mut m);
            assert!(compare(&m).is_err(), "mutation {i}");
        }
    }

    #[test]
    fn the_last_allowed_option_can_be_locked_and_the_owner_can_defer_an_immaterial_rule() {
        let mut m = small();
        m.groups = vec![MenuGroup(
            (0..64)
                .map(|i| (format!("item{i:02}"), vec![i, 0, 0]))
                .collect(),
        )];
        m.caps[0] = 100;
        m.condition = Some(MenuCondition::Choice {
            require: "item63".into(),
        });
        let report = compare(&m).unwrap();
        assert!(report.summary.contains("unchanged"));
        let MenuOutcome::Choice {
            free: Some(a),
            required: Some(b),
            ..
        } = report.outcome
        else {
            panic!()
        };
        assert_eq!((a.at, b.at, a.increase, b.increase), (0, 63, 0, 0));
        m.condition = None;
        m.locked = names(&["item63"]);
        let report = compare(&m).unwrap();
        assert_eq!((report.examined, report.eligible), (64, 1));
        assert_eq!(report.outcome, MenuOutcome::Exact { best: Some(b) });
        m.groups[0].0.insert("extra".into(), vec![0; 3]);
        assert!(compare(&m).is_ok());
    }

    #[test]
    fn supports_many_breakpoints_and_solves_billion_scale_products_via_bnb() {
        let mut m = small();
        m.groups.truncate(1);
        for i in 0..8 {
            let weight = 1_u64 << i;
            m.groups.push(MenuGroup(BTreeMap::from([
                (format!("a{i}"), vec![weight, 0, 0]),
                (format!("b{i}"), vec![0, weight, 0]),
            ])));
        }
        m.caps[1] = 255;
        m.condition = fee("time", &["always"]);
        let small_rep = compare(&m).unwrap();
        let MenuOutcome::Extra {
            steps: ref small_steps,
            ..
        } = small_rep.outcome
        else {
            panic!()
        };
        assert_eq!(small_steps.len(), 257);
        for i in 8..22 {
            m.groups.push(MenuGroup(
                (0..3).map(|j| (format!("c{i}-{j}"), vec![0; 3])).collect(),
            ));
        }
        let big_rep = compare(&m).unwrap();
        assert_eq!(big_rep.examined, 1_224_440_064);
        let MenuOutcome::Extra {
            steps: ref big_steps,
            ..
        } = big_rep.outcome
        else {
            panic!()
        };
        assert_eq!(big_steps.len(), 257);
        assert_eq!(big_steps[0].from, 0);
        assert_eq!(big_steps[255].from, 255);
        assert_eq!(big_steps[256].from, 256);
        assert!(big_steps[256].base.is_none());
    }

    #[test]
    fn bnb_matches_exhaustive_across_all_outcomes_ties_and_infeasible_diagnosis() {
        let base = MenuSpec {
            status: MenuStatus::Model,
            evidence: MenuEvidence::ExactAdditive,
            units: names(&["cost", "latency", "power"]),
            caps: vec![500, 260, 95],
            fixed: vec![10, 5, 2],
            target: "cost".into(),
            maximize_within_limit: false,
            groups: vec![
                group(&[
                    ("G1", [40, 80, 20]),
                    ("G2", [40, 70, 20]),
                    ("G3", [55, 50, 15]),
                    ("G4", [30, 110, 35]),
                ]),
                group(&[
                    ("V1", [50, 60, 18]),
                    ("V2", [65, 45, 14]),
                    ("V3", [35, 95, 28]),
                ]),
                group(&[
                    ("A1", [45, 55, 22]),
                    ("A2", [45, 55, 22]),
                    ("A3", [70, 30, 12]),
                ]),
                group(&[
                    ("E1", [60, 40, 19]),
                    ("E2", [80, 25, 10]),
                    ("E3", [25, 90, 32]),
                ]),
            ],
            banned: vec![["G4".into(), "E3".into()], ["V3".into(), "A3".into()]],
            locked: vec![],
            condition: None,
            support: vec![],
        };

        // 1. Exact minimize + proof_census
        let menu_ref = Menu::prepare(&base).unwrap();
        let exh_rep = compare(&base).unwrap();
        let bnb_rep = bnb::compare_bnb(&menu_ref).unwrap();
        assert_eq!(exh_rep, bnb_rep);
        let MenuOutcome::Exact { best: ref win } = exh_rep.outcome else {
            panic!()
        };
        assert_eq!(
            proof_census(&menu_ref, win.as_ref()).unwrap(),
            bnb::proof_census_bnb(&menu_ref, win.as_ref()).unwrap()
        );

        // 2. Maximize within limit
        let mut max_m = base.clone();
        max_m.maximize_within_limit = true;
        max_m.caps[0] = 240;
        let max_ref = Menu::prepare(&max_m).unwrap();
        let exh_max = compare(&max_m).unwrap();
        let bnb_max = bnb::compare_bnb(&max_ref).unwrap();
        assert_eq!(exh_max, bnb_max);
        let MenuOutcome::Exact { best: ref mwin } = exh_max.outcome else {
            panic!()
        };
        assert_eq!(
            proof_census(&max_ref, mwin.as_ref()).unwrap(),
            bnb::proof_census_bnb(&max_ref, mwin.as_ref()).unwrap()
        );

        // 3. Choice & Extra fee conditions
        let mut ch_m = base.clone();
        ch_m.condition = Some(MenuCondition::Choice {
            require: "G3".into(),
        });
        assert_eq!(
            compare(&ch_m).unwrap(),
            bnb::compare_bnb(&Menu::prepare(&ch_m).unwrap()).unwrap()
        );
        let mut ex_m = base.clone();
        ex_m.condition = fee("latency", &["G1", "V1"]);
        assert_eq!(
            compare(&ex_m).unwrap(),
            bnb::compare_bnb(&Menu::prepare(&ex_m).unwrap()).unwrap()
        );

        // 4. Infeasible L1 diagnosis
        let mut inf_m = base;
        inf_m.caps = vec![100, 120, 40];
        let inf_ref = Menu::prepare(&inf_m).unwrap();
        let (f_exh, _, _) = proof_census(&inf_ref, None).unwrap();
        let (f_bnb, _, _) = bnb::proof_census_bnb(&inf_ref, None).unwrap();
        assert_eq!(f_exh, f_bnb);
        assert_eq!(
            diagnose_infeasible(&inf_ref, &f_exh),
            bnb::diagnose_infeasible_bnb(&inf_ref, &f_bnb)
        );
    }

    #[test]
    fn analyze_table_solves_four_billion_combinations_with_ties_runner_up_and_flips() {
        // 4^16 = 4,294,967,296 combinations across 16 subsystems.
        let mut rows = Vec::new();
        for g in 0..16 {
            let tag = format!("S{g:02}");
            if g < 2 {
                // Two groups with exact ties on the optimal frontier (cost=12, lat=10, cov=1).
                rows.push(format!("{tag} {tag}_A 12 10 8 1"));
                rows.push(format!("{tag} {tag}_B 12 10 8 1"));
                rows.push(format!("{tag} {tag}_C 8 35 20 1"));
                rows.push(format!("{tag} {tag}_D 15 8 6 1"));
            } else {
                rows.push(format!("{tag} {tag}_A 10 10 8 1"));
                rows.push(format!("{tag} {tag}_B 13 8 7 1"));
                rows.push(format!("{tag} {tag}_C 7 32 19 0"));
                rows.push(format!("{tag} {tag}_D 18 6 5 1"));
            }
        }
        let tbl = MenuTableInput {
            columns: "cost=* lat<=165 pwr<=140 cov>=16".into(),
            target: "cost".into(),
            rows,
            fixed: None,
            banned: vec!["S00_C S01_C".into(), "S02_A S03_C".into()],
            locked: vec!["S15_A".into()],
            maximize: false,
            inspect_sets: vec![],
        };
        let out = analyze_table(&tbl).unwrap();
        assert_eq!(out.translation_audit.combinations, 4_294_967_296);
        let MenuOutcome::Exact { best: Some(ref win) } = out.analysis.report.outcome else {
            panic!("expected feasible winner on 4^16 menu")
        };
        // cov>=16 forces all 16 groups to pick cov=1 options (eliminating *_C in g>=2).
        // In g>=2 (14 groups), *_A costs 10 (lat=10, pwr=8) -> 140 cost, 140 lat, 112 pwr.
        // In g=0,1: *_C has cost=8, lat=35, pwr=20, cov=1!
        // Can we pick ONE *_C in g=0 or g=1?
        // With one *_C + one *_A in {g0,g1} + 14 *_A:
        // lat = 35 + 10 + 140 = 185 > 165 unless we swap lat=10 -> lat=6 (*_D, +8 cost, -4 lat)
        // or lat=8 (*_B, +3 cost, -2 lat)!
        // Let's check: to save 20 lat from 185 -> 165 using *_B (-2 lat for +3 cost, ratio 1.5/lat)
        // needs ten *_B swaps (+30 cost) vs saving +4 cost on *_C (net worse!).
        // Even five *_D swaps (-4 lat for +8 cost = +40 cost) is net worse!
        // So optimal chooses {*_A or *_B} in g0 and {*_A or *_B} in g1 (4 tied witnesses!) + *_A in g2..15:
        // cost = 2*12 + 14*10 = 164, lat = 160 <= 165, pwr = 128 <= 135, cov = 16 >= 16!
        assert_eq!(win.at, 164);
        let ties = out.analysis.optimal_ties.as_ref().unwrap();
        assert_eq!(ties.count, 4);
        assert_eq!(ties.witnesses.len(), 4);
        let ru = out.analysis.runner_up.as_ref().unwrap();
        assert_eq!(ru.objective, 167); // swapping one g0/g1 *_A(12)->*_D(15) or g2..14 *_A(10)->*_B(13) gives 167!
        let lat_flip = out
            .analysis
            .sensitivity
            .flips
            .iter()
            .find(|f| f.target == "lat")
            .unwrap();
        // Relaxing lat from 165 to 183 admits S00_C/S01_C paired with one *_B swap (cost 163 < 164, pwr 139 <= 140)!
        assert_eq!(lat_flip.objective_at_threshold, Some(163));
    }

    #[test]
    fn analyze_returns_winner_rivals_and_reoptimized_sensitivity_in_one_pass() {
        let m = MenuSpec {
            status: MenuStatus::Model,
            evidence: MenuEvidence::ExactAdditive,
            units: names(&["reward", "cost", "mass"]),
            caps: vec![19, 8, 12],
            fixed: vec![2, 1, 1],
            target: "reward".into(),
            maximize_within_limit: true,
            groups: vec![
                group(&[("A", [5, 4, 3]), ("B", [10, 7, 5]), ("C", [17, 7, 4])]),
                group(&[("X", [4, 2, 1]), ("Y", [7, 2, 6])]),
            ],
            banned: vec![["B".into(), "X".into()]],
            locked: vec![],
            condition: None,
            support: vec![],
        };
        let a = analyze(&m).unwrap();
        let MenuOutcome::Exact { best: Some(win) } = &a.report.outcome else {
            panic!("expected feasible winner");
        };
        assert_eq!(win.options, ["A", "Y"]);
        assert_eq!(win.at, 14);
        assert_eq!(a.rivals.len(), 2);
        assert_eq!(a.omitted_exclusions, 0);
        assert_eq!(a.sensitivity.omitted, 0);
        let cost_flip = a
            .sensitivity
            .flips
            .iter()
            .find(|f| f.target == "cost")
            .unwrap();
        let better = cost_flip.first_better.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(better.options, ["B", "Y"]);
        assert_eq!(better.increase, 2);
        assert_eq!(cost_flip.objective_at_threshold, Some(19));
        assert_eq!(cost_flip.last_non_improving_cap, Some(9));
        assert_eq!(cost_flip.admitted_better_count, Some(1));
        assert_eq!(cost_flip.tied_witnesses.len(), 1);
        // Proof-grade census funnel & eliminations
        assert_eq!(a.funnel.examined, 6);
        assert_eq!(a.funnel.lock_valid, 6);
        assert_eq!(a.funnel.pair_valid, 5);
        assert_eq!(a.funnel.feasible, 2); // A+X (11) and A+Y (14)
        assert_eq!(a.funnel.strictly_better_infeasible, 1); // B+Y (19, blocked by cost=10>8)
        let opt_ties = a.optimal_ties.as_ref().unwrap();
        assert_eq!(opt_ties.count, 1);
        assert_eq!(opt_ties.witnesses[0].options, ["A", "Y"]);
        let ru = a.runner_up.as_ref().unwrap();
        assert_eq!(ru.objective, 11);
        assert_eq!(ru.gap, 3);
        assert_eq!(ru.count, 1);
        assert_eq!(ru.witnesses[0].options, ["A", "X"]);
    }

    #[test]
    fn analyze_surfaces_all_optimal_ties_runner_up_ties_and_tied_threshold_witnesses() {
        let m = MenuSpec {
            status: MenuStatus::Model,
            evidence: MenuEvidence::ExactAdditive,
            units: names(&["cost", "cap"]),
            caps: vec![MAX_INTEGER, 5],
            fixed: vec![0, 0],
            target: "cost".into(),
            maximize_within_limit: false,
            groups: vec![MenuGroup(BTreeMap::from([
                ("A1".into(), vec![4, 5]),
                ("A2".into(), vec![4, 5]),
                ("A3".into(), vec![6, 5]),
                ("A4".into(), vec![6, 5]),
                ("B1".into(), vec![2, 6]),
                ("B2".into(), vec![2, 6]),
            ]))],
            banned: vec![],
            locked: vec![],
            condition: None,
            support: vec![],
        };
        let a = analyze(&m).unwrap();
        assert_eq!(a.funnel.examined, 6);
        assert_eq!(a.funnel.feasible, 4);
        assert_eq!(a.optimal_ties.as_ref().unwrap().count, 2);
        assert_eq!(a.optimal_ties.as_ref().unwrap().witnesses.len(), 2);
        assert_eq!(a.runner_up.as_ref().unwrap().objective, 6);
        assert_eq!(a.runner_up.as_ref().unwrap().count, 2);
        assert_eq!(a.runner_up.as_ref().unwrap().witnesses.len(), 2);
        let flip = &a.sensitivity.flips[0];
        assert_eq!(flip.last_non_improving_cap, Some(5));
        assert_eq!(flip.admitted_better_count, Some(2));
        assert_eq!(flip.tied_witnesses.len(), 2);
    }

    #[test]
    fn analyze_table_decodes_lower_bounds_inspects_sets_and_diagnoses_infeasible_menus() {
        let tbl = MenuTableInput {
            columns: "cost=* z1>=2 z2>=2".into(),
            target: "cost".into(),
            rows: vec![
                "R0 R0_off 0 0 0".into(),
                "R0 R0_on 10 1 1".into(),
                "R1 R1_off 0 0 0".into(),
                "R1 R1_on 12 1 1".into(),
                "R2 R2_off 0 0 0".into(),
                "R2 R2_on 15 1 0".into(),
            ],
            fixed: None,
            banned: vec![],
            locked: vec![],
            maximize: false,
            inspect_sets: vec![
                vec!["R0_on".into(), "R1_on".into(), "R2_off".into()],
                vec!["R0_on".into(), "R1_off".into(), "R2_on".into()],
            ],
        };
        let out = analyze_table(&tbl).unwrap();
        assert_eq!(out.translation_audit.entered_bounds["z1"], ">= 2");
        assert_eq!(out.analysis.winner_margins.as_ref().unwrap()["cost"].total, 22);
        assert_eq!(out.analysis.winner_margins.as_ref().unwrap()["z1"].slack, Some(0));
        assert_eq!(out.inspected_sets.len(), 2);
        assert!(out.inspected_sets[0].feasible);
        assert!(!out.inspected_sets[1].feasible);
        assert_eq!(out.inspected_sets[1].margins["z2"].slack, Some(-1));

        let impossible = MenuTableInput {
            columns: "cost<=15 z1>=2".into(),
            target: "cost".into(),
            rows: vec![
                "R0 R0_off 0 0".into(),
                "R0 R0_on 10 1".into(),
                "R1 R1_off 0 0".into(),
                "R1 R1_on 12 1".into(),
            ],
            ..Default::default()
        };
        let inf = analyze_table(&impossible).unwrap();
        assert_eq!(inf.analysis.funnel.feasible, 0);
        let diag = inf.analysis.infeasible_diagnosis.unwrap();
        assert!(!diag.minimal_blocking_columns.is_empty());
        assert!(diag.min_joint_relaxation.is_some());
    }
}
