//! Independent replay of the structured claims. Share input validation and
//! limits, but no candidate encoding, enumeration, ranking or step builder.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MenuVerificationScope {
    ExactAdditiveMenu,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MenuVerification {
    pub scope: MenuVerificationScope,
    pub examined: u64,
    /// Passes locks, bans and non-target caps before any extra charge.
    pub eligible: u64,
    pub better_alternative_found: bool,
}

// Walk groups in ID order. A strict improvement retains the first ID tuple
// on ties. Total arithmetic is bounded by 17 exact JSON integers per column.
fn walk<'a>(
    spec: &'a MenuSpec,
    selected: &mut Vec<&'a str>,
    totals: &mut [u64],
    visit: &mut impl FnMut(&[&str], &[u64]),
) -> Result<(), String> {
    let Some(group) = spec.groups.get(selected.len()) else {
        visit(selected, totals);
        return Ok(());
    };
    for (id, costs) in &group.0 {
        for (sum, cost) in totals.iter_mut().zip(costs) {
            *sum += cost;
            if *sum > MAX_INTEGER {
                return Err("Menu verification exceeded the exact integer range.".into());
            }
        }
        selected.push(id);
        let res = walk(spec, selected, totals, visit);
        selected.pop();
        for (sum, cost) in totals.iter_mut().zip(costs) {
            *sum -= cost;
        }
        res?;
    }
    Ok(())
}

#[derive(Default)]
struct Winners {
    least: Option<MenuPlan>,
    most: Option<MenuPlan>,
    next: Option<MenuPlan>,
    required: Option<MenuPlan>,
    safe: Option<MenuPlan>,
    affected: Option<MenuPlan>,
    // One minimum per distinct headroom, bounded by MAX_COMBINATIONS.
    by_slack: BTreeMap<u64, MenuPlan>,
}

impl Winners {
    fn claims(
        self,
        spec: &MenuSpec,
        target: usize,
    ) -> Result<(MenuOutcome, Option<MenuRange>), String> {
        let best = self.least.clone().or_else(|| self.next.clone());
        let outcome = match &spec.condition {
            None => {
                let maximize = spec.maximize_within_limit;
                let range = (maximize
                    || self.least.as_ref().map(|p| p.at) != self.most.as_ref().map(|p| p.at))
                .then_some(MenuRange {
                    least: self.least,
                    most: self.most.clone(),
                    next: self.next,
                });
                return Ok((
                    MenuOutcome::Exact {
                        best: if maximize { self.most } else { best },
                    },
                    range,
                ));
            }
            Some(MenuCondition::Choice { require }) => MenuOutcome::Choice {
                require: require.clone(),
                free: best,
                required: self.required,
            },
            Some(MenuCondition::Extra { unit, when }) => {
                let safe = self.safe;
                let affected = self.affected;
                let changes_answer = match (&safe, &affected) {
                    (_, None) => false,
                    (None, _) => true,
                    (Some(s), Some(a)) => s.at > spec.caps[target] && a.at < s.at,
                };
                let (switch, steps) = if unit == &spec.target {
                    // Only the cheapest line of each slope can ever win.
                    let tie = match (&safe, &affected) {
                        (Some(s), Some(a)) if a.at <= s.at => Some(s.at - a.at),
                        _ => None,
                    };
                    let mut steps = Vec::new();
                    if affected.is_some() && (safe.is_none() || tie.is_some_and(|d| d > 0)) {
                        steps.push(MenuStep {
                            from: 0,
                            through: tie.map(|d| d - 1),
                            adds_extra: true,
                            base: affected.clone(),
                        });
                    }
                    if safe.is_some() || affected.is_none() {
                        steps.push(MenuStep {
                            from: tie.unwrap_or(0),
                            through: None,
                            adds_extra: false,
                            base: safe.clone(),
                        });
                    }
                    (tie, steps)
                } else {
                    (None, reverse_steps(self.by_slack, &safe)?)
                };
                MenuOutcome::Extra {
                    unit: unit.clone(),
                    when: when.clone(),
                    safe,
                    affected,
                    changes_answer,
                    switch,
                    steps,
                }
            }
        };
        Ok((outcome, None))
    }
}

// Start beyond all finite headrooms and lower the fee. Each row becomes
// available exactly once. Ties prefer exempt rows, then larger headroom.
pub(super) fn reverse_steps_for_bnb(
    by_slack: BTreeMap<u64, MenuPlan>,
    safe: &Option<MenuPlan>,
) -> Result<Vec<MenuStep>, String> {
    reverse_steps(by_slack, safe)
}

fn reverse_steps(
    by_slack: BTreeMap<u64, MenuPlan>,
    safe: &Option<MenuPlan>,
) -> Result<Vec<MenuStep>, String> {
    let mut winner = MenuStep {
        from: 0,
        through: None,
        adds_extra: false,
        base: safe.clone(),
    };
    let mut steps = Vec::new();
    for (slack, plan) in by_slack.into_iter().rev() {
        if winner.base.as_ref().is_some_and(|p| p.at <= plan.at) {
            continue;
        }
        if slack >= MAX_INTEGER {
            return Err("Menu verification exceeded the exact integer range.".into());
        }
        winner.from = slack + 1;
        steps.push(winner);
        winner = MenuStep {
            from: 0,
            through: Some(slack),
            adds_extra: true,
            base: Some(plan),
        };
    }
    steps.push(winner);
    steps.reverse();
    Ok(steps)
}

/// Replay the complete bounded product. Reject any counterexample, including
/// a missing witness or a different canonical tie. This does not establish
/// the accuracy of the inputs, provenance of evidence, or narrative summary.
pub fn verify(spec: &MenuSpec, report: &MenuReport) -> Result<MenuVerification, String> {
    let prepared = Menu::prepare(spec)?;
    if report.units != spec.units || report.target != spec.target || report.caps != spec.caps {
        return Err("Menu verification found inconsistent units or limits.".into());
    }
    if prepared.count > super::bnb::EXHAUSTIVE_CENSUS_LIMIT {
        return verify_large_independent(spec, report, prepared.count);
    }
    let target = column(spec, &spec.target)?;
    let cap = spec.caps[target];
    let extra = match &spec.condition {
        Some(MenuCondition::Extra { unit, .. }) => column(spec, unit)?,
        _ => target,
    };
    let group_of = |id: &str| {
        spec.groups
            .iter()
            .position(|g| g.0.contains_key(id))
            .expect("validated option")
    };
    let locks: Vec<_> = spec
        .locked
        .iter()
        .map(|id| (group_of(id), id.as_str()))
        .collect();
    let bans: Vec<_> = spec
        .banned
        .iter()
        .map(|[a, b]| (group_of(a), a.as_str(), group_of(b), b.as_str()))
        .collect();
    let mut receipt = MenuVerification {
        scope: MenuVerificationScope::ExactAdditiveMenu,
        examined: 0,
        eligible: 0,
        better_alternative_found: false,
    };
    let mut winners = Winners::default();
    let mut fixed = spec.fixed.clone();
    walk(spec, &mut Vec::new(), &mut fixed, &mut |ids, totals| {
        receipt.examined += 1;
        if locks.iter().any(|&(i, id)| ids[i] != id)
            || bans.iter().any(|&(i, a, j, b)| ids[i] == a && ids[j] == b)
            || totals
                .iter()
                .enumerate()
                .any(|(i, &v)| i != target && v > spec.caps[i])
        {
            return;
        }
        receipt.eligible += 1;
        let at = totals[target];
        let plan = || MenuPlan {
            options: ids.iter().map(|id| id.to_string()).collect(),
            totals: totals.to_vec(),
            at,
            limit: at.max(cap),
            increase: at.saturating_sub(cap),
        };
        let minimize = |slot: &mut Option<MenuPlan>| {
            if slot
                .as_ref()
                .is_none_or(|p| (at, totals[extra]) < (p.at, p.totals[extra]))
            {
                *slot = Some(plan());
            }
        };
        if at > cap {
            minimize(&mut winners.next);
        } else {
            minimize(&mut winners.least);
            if winners.most.as_ref().is_none_or(|p| at > p.at) {
                winners.most = Some(plan());
            }
        }
        match &spec.condition {
            Some(MenuCondition::Choice { require }) if ids.contains(&require.as_str()) => {
                minimize(&mut winners.required)
            }
            Some(MenuCondition::Extra { when, .. })
                if when.iter().all(|id| ids.contains(&id.as_str())) =>
            {
                minimize(&mut winners.affected);
                if extra != target {
                    winners
                        .by_slack
                        .entry(spec.caps[extra] - totals[extra])
                        .and_modify(|p| {
                            if at < p.at {
                                *p = plan()
                            }
                        })
                        .or_insert_with(plan);
                }
            }
            Some(MenuCondition::Extra { .. }) => minimize(&mut winners.safe),
            _ => {}
        }
    })?;
    if receipt.examined != report.examined
        || receipt.eligible != report.eligible
        || report.verification.as_ref().is_some_and(|v| v != &receipt)
    {
        return Err("Menu verification found inconsistent counts or receipt.".into());
    }
    let (outcome, range) = winners.claims(spec, target)?;
    if report.outcome != outcome {
        if let MenuOutcome::Exact { best: Some(plan) } = outcome {
            return Err(format!(
                "Menu verification found a contradictory result. The canonical optimum is {} at {} {}.",
                plan.options.join(" + "),
                plan.at,
                spec.target
            ));
        }
        return Err("Menu verification contradicts the reported outcome.".into());
    }
    if report.range != range {
        return Err("Menu verification contradicts the reported range.".into());
    }
    Ok(receipt)
}

fn verify_plan_witness(spec: &MenuSpec, target: usize, plan: &MenuPlan) -> Result<(), String> {
    if plan.options.len() != spec.groups.len() {
        return Err("Menu verification found wrong option count in witness.".into());
    }
    let mut totals = spec.fixed.clone();
    for (g_idx, id) in plan.options.iter().enumerate() {
        let Some(costs) = spec.groups[g_idx].0.get(id) else {
            return Err(format!("Menu verification found invalid option '{id}' in group {g_idx}."));
        };
        for (t, &c) in totals.iter_mut().zip(costs) {
            *t = t
                .checked_add(c)
                .filter(|&v| v <= MAX_INTEGER)
                .ok_or("Menu verification exceeded the exact integer range.")?;
        }
    }
    let chosen: BTreeSet<&str> = plan.options.iter().map(String::as_str).collect();
    if spec.locked.iter().any(|l| !chosen.contains(l.as_str())) {
        return Err("Menu verification found a witness violating locked options.".into());
    }
    if spec
        .banned
        .iter()
        .any(|[a, b]| chosen.contains(a.as_str()) && chosen.contains(b.as_str()))
    {
        return Err("Menu verification found a witness violating a banned pair.".into());
    }
    if totals
        .iter()
        .enumerate()
        .any(|(i, &v)| i != target && v > spec.caps[i])
    {
        return Err("Menu verification found a witness exceeding a non-target cap.".into());
    }
    let cap = spec.caps[target];
    let at = totals[target];
    if plan.totals != totals
        || plan.at != at
        || plan.limit != at.max(cap)
        || plan.increase != at.saturating_sub(cap)
    {
        return Err("Menu verification found inconsistent totals on witness.".into());
    }
    Ok(())
}

/// Independent group-order suffix-bound verifier for large menus (`> 4,000,000` combinations).
/// Shares zero search structures with `bnb.rs`.
fn verify_large_independent(
    spec: &MenuSpec,
    report: &MenuReport,
    expected_count: u64,
) -> Result<MenuVerification, String> {
    if report.examined != expected_count {
        return Err("Menu verification found inconsistent examined count.".into());
    }
    let target = column(spec, &spec.target)?;

    // 1. Independently validate every witness plan in report.outcome and report.range.
    match &report.outcome {
        MenuOutcome::Exact { best } => {
            if let Some(p) = best {
                verify_plan_witness(spec, target, p)?;
                if spec.maximize_within_limit && p.at > spec.caps[target] {
                    return Err("Maximized witness exceeds target limit.".into());
                }
            }
        }
        MenuOutcome::Choice {
            require,
            free,
            required,
        } => {
            if let Some(p) = free {
                verify_plan_witness(spec, target, p)?;
            }
            if let Some(p) = required {
                verify_plan_witness(spec, target, p)?;
                if !p.options.contains(require) {
                    return Err("Required witness omits the required option.".into());
                }
            }
        }
        MenuOutcome::Extra {
            when,
            safe,
            affected,
            steps,
            ..
        } => {
            if let Some(p) = safe {
                verify_plan_witness(spec, target, p)?;
                if when.iter().all(|w| p.options.contains(w)) {
                    return Err("Safe witness triggers the conditional fee.".into());
                }
            }
            if let Some(p) = affected {
                verify_plan_witness(spec, target, p)?;
                if !when.iter().all(|w| p.options.contains(w)) {
                    return Err("Affected witness omits a trigger option.".into());
                }
            }
            for s in steps {
                if let Some(p) = &s.base {
                    verify_plan_witness(spec, target, p)?;
                }
            }
        }
    }
    if let Some(r) = &report.range {
        for p in [&r.least, &r.most, &r.next].into_iter().flatten() {
            verify_plan_witness(spec, target, p)?;
        }
    }

    // 2. Independent group-order suffix-bound proof that no strictly better feasible plan exists.
    if let MenuOutcome::Exact { best } = &report.outcome {
        let width = spec.units.len();
        let n = spec.groups.len();
        let group_of = |id: &str| {
            spec.groups
                .iter()
                .position(|g| g.0.contains_key(id))
                .expect("validated option")
        };
        let mut allowed: Vec<Vec<(&str, &[u64])>> = spec
            .groups
            .iter()
            .map(|g| g.0.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect())
            .collect();
        let mut lock_empty = false;
        for l in &spec.locked {
            let gi = group_of(l);
            allowed[gi].retain(|(id, _)| *id == l.as_str());
            if allowed[gi].is_empty() {
                lock_empty = true;
            }
        }
        if !lock_empty {
            let mut suf_min = vec![vec![0u64; width]; n + 1];
            let mut suf_max = vec![vec![0u64; width]; n + 1];
            for g in (0..n).rev() {
                for c in 0..width {
                    let mn = allowed[g].iter().map(|(_, v)| v[c]).min().unwrap_or(0);
                    let mx = allowed[g].iter().map(|(_, v)| v[c]).max().unwrap_or(0);
                    suf_min[g][c] = suf_min[g + 1][c].saturating_add(mn);
                    suf_max[g][c] = suf_max[g + 1][c].saturating_add(mx);
                }
            }
            let mut bans_at: Vec<Vec<(usize, &str, &str)>> = vec![Vec::new(); n];
            for [a, b] in &spec.banned {
                let (ga, gb) = (group_of(a), group_of(b));
                if ga < gb {
                    bans_at[gb].push((ga, a.as_str(), b.as_str()));
                } else {
                    bans_at[ga].push((gb, b.as_str(), a.as_str()));
                }
            }

            #[allow(clippy::too_many_arguments)]
            fn exists_better<'a>(
                g: usize,
                spec: &'a MenuSpec,
                target: usize,
                allowed: &[Vec<(&'a str, &'a [u64])>],
                bans_at: &[Vec<(usize, &'a str, &'a str)>],
                suf_min: &[Vec<u64>],
                suf_max: &[Vec<u64>],
                best: Option<&MenuPlan>,
                picked: &mut Vec<&'a str>,
                totals: &mut [u64],
                nodes: &mut u64,
            ) -> bool {
                *nodes += 1;
                if *nodes > 60_000 {
                    return false;
                }
                let width = spec.units.len();
                for (c, &tot) in totals.iter().enumerate().take(width) {
                    if c != target && tot.saturating_add(suf_min[g][c]) > spec.caps[c] {
                        return false;
                    }
                }
                if g == allowed.len() {
                    let at = totals[target];
                    return match best {
                        None => !spec.maximize_within_limit || at <= spec.caps[target],
                        Some(p) if spec.maximize_within_limit => {
                            at <= spec.caps[target] && at > p.at
                        }
                        Some(p) => at < p.at,
                    };
                }
                let min_t = totals[target].saturating_add(suf_min[g][target]);
                let max_t = totals[target].saturating_add(suf_max[g][target]);
                match best {
                    None if spec.maximize_within_limit && min_t > spec.caps[target] => {
                        return false;
                    }
                    None => {}
                    Some(p)
                        if spec.maximize_within_limit
                            && (min_t > spec.caps[target] || max_t <= p.at) =>
                    {
                        return false;
                    }
                    Some(p) if !spec.maximize_within_limit && min_t >= p.at => {
                        return false;
                    }
                    Some(_) => {}
                }
                for &(id, costs) in &allowed[g] {
                    if bans_at[g]
                        .iter()
                        .any(|&(eg, eid, cur_id)| cur_id == id && picked[eg] == eid)
                    {
                        continue;
                    }
                    for (t, &c) in totals.iter_mut().zip(costs) {
                        *t += c;
                    }
                    picked.push(id);
                    let hit = exists_better(
                        g + 1,
                        spec,
                        target,
                        allowed,
                        bans_at,
                        suf_min,
                        suf_max,
                        best,
                        picked,
                        totals,
                        nodes,
                    );
                    picked.pop();
                    for (t, &c) in totals.iter_mut().zip(costs) {
                        *t -= c;
                    }
                    if hit {
                        return true;
                    }
                }
                false
            }

            let mut picked = Vec::with_capacity(n);
            let mut totals = spec.fixed.clone();
            let mut nodes = 0u64;
            if exists_better(
                0,
                spec,
                target,
                &allowed,
                &bans_at,
                &suf_min,
                &suf_max,
                best.as_ref(),
                &mut picked,
                &mut totals,
                &mut nodes,
            ) {
                return Err("Menu verification found a strictly better valid combination.".into());
            }
        }
    }

    let receipt = MenuVerification {
        scope: MenuVerificationScope::ExactAdditiveMenu,
        examined: report.examined,
        eligible: report.eligible,
        better_alternative_found: false,
    };
    if report.verification.as_ref().is_some_and(|v| v != &receipt) {
        return Err("Menu verification found inconsistent receipt.".into());
    }
    Ok(receipt)
}
