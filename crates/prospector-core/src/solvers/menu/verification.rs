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
    totals: [u64; MAX_COLUMNS],
    visit: &mut impl FnMut(&[&str], &[u64]),
) -> Result<(), String> {
    let Some(group) = spec.groups.get(selected.len()) else {
        visit(selected, &totals[..spec.units.len()]);
        return Ok(());
    };
    for (id, costs) in &group.0 {
        let mut next = totals;
        for (sum, cost) in next.iter_mut().zip(costs) {
            *sum += cost;
            if *sum > MAX_INTEGER {
                return Err("Menu verification exceeded the exact integer range.".into());
            }
        }
        selected.push(id);
        walk(spec, selected, next, visit)?;
        selected.pop();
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
        if steps.len() + 1 >= MAX_STEPS || slack >= MAX_INTEGER {
            return Err("Menu verification exceeded the interval budget or integer range.".into());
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
    Menu::prepare(spec)?;
    if report.units != spec.units || report.target != spec.target || report.caps != spec.caps {
        return Err("Menu verification found inconsistent units or limits.".into());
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
    let mut fixed = [0; MAX_COLUMNS];
    fixed[..spec.fixed.len()].copy_from_slice(&spec.fixed);
    walk(spec, &mut Vec::new(), fixed, &mut |ids, totals| {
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
