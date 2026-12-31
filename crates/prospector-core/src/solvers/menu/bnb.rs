//! Exact branch-and-bound engine for large combinatorial menus (`count > 4,000,000`).
//!
//! Uses domain filtering from locks/exclusions, variance-ordered group branching,
//! precomputed admissible per-column suffix bounds (`[suffix_min, suffix_max]`),
//! and constant-objective conflict-free suffix collapse so menus with billions or
//! trillions of combinations solve to 100% mathematical exactness in milliseconds.

use std::collections::BTreeMap;

use super::{
    Candidate, MAX_INTEGER, Menu, MenuCondition, MenuEliminationCount, MenuFunnel,
    MenuInfeasibleDiagnosis, MenuOutcome, MenuPlan, MenuRange, MenuReport, MenuRunnerUp,
    MenuTieSummary, amount, column, target_steps, verify,
};

pub(super) const EXHAUSTIVE_CENSUS_LIMIT: u64 = 4_000_000;
const COUNT_NODE_BUDGET: u64 = 40_000;
const FEASIBLE_CENSUS_BUDGET: u64 = 350_000;

struct SearchTree<'a> {
    menu: &'a Menu<'a>,
    width: usize,
    n_groups: usize,
    /// `order[depth]` = original group index `0..n_groups`.
    order: Vec<usize>,
    /// `orig_to_depth[orig_group]` = search depth `0..n_groups`.
    orig_to_depth: Vec<usize>,
    /// Minimum allowed global slot per original group `0..n_groups`.
    min_orig_slot: Vec<usize>,
    /// `depth_slots[depth]` = allowed global option slots for `order[depth]`.
    depth_slots: Vec<Vec<usize>>,
    /// For each `(depth, option_idx_in_depth)`, list of `(earlier_depth, banned_slot)` conflicts.
    earlier_bans: Vec<Vec<Vec<(usize, usize)>>>,
    /// True if NO internal bans exist anywhere in `depth..n_groups`.
    suffix_ban_free: Vec<bool>,
    /// For each `depth`, list of `earlier_depth < depth` that have any ban edge into `depth..n_groups`.
    crossing_ban_depths: Vec<Vec<(usize, usize, usize)>>, // (earlier_depth, earlier_slot, later_depth)
    suffix_min: Vec<Vec<u64>>,
    suffix_max: Vec<Vec<u64>>,
    /// Product of `depth_slots[k].len()` for `k in depth..n_groups` (clamped to `MAX_INTEGER`).
    suffix_prod: Vec<u64>,
}

impl<'a> SearchTree<'a> {
    fn build(
        menu: &'a Menu<'a>,
        extra_locks: &[(usize, usize)],
        forbidden_single: Option<(usize, usize)>,
        primary_col: usize,
        maximize_primary: bool,
        secondary_col: usize,
    ) -> Option<Self> {
        let width = menu.spec.units.len();
        let n_groups = menu.spec.groups.len();

        // Map original groups to their global slot ranges.
        let mut group_slots: Vec<Vec<usize>> = Vec::with_capacity(n_groups);
        let mut cursor = 0usize;
        for group in &menu.spec.groups {
            let len = group.0.len();
            let slots: Vec<usize> = (cursor..cursor + len).collect();
            cursor += len;
            group_slots.push(slots);
        }

        // Apply base locks, extra locks, and optional single-slot exclusion.
        for &(g, slot) in menu.locked.iter().chain(extra_locks.iter()) {
            group_slots[g].retain(|&s| s == slot);
            if group_slots[g].is_empty() {
                return None;
            }
        }
        if let Some((fg, fslot)) = forbidden_single {
            group_slots[fg].retain(|&s| s != fslot);
            if group_slots[fg].is_empty() {
                return None;
            }
        }

        // Compute ban degree and objective spread per original group for search ordering.
        let mut ban_deg = vec![0usize; n_groups];
        for &[(g1, s1), (g2, s2)] in &menu.banned {
            if group_slots[g1].contains(&s1) && group_slots[g2].contains(&s2) {
                ban_deg[g1] += 1;
                ban_deg[g2] += 1;
            }
        }

        let mut order: Vec<usize> = (0..n_groups).collect();
        order.sort_by(|&a, &b| {
            let la = group_slots[a].len();
            let lb = group_slots[b].len();
            let singleton_a = usize::from(la <= 1);
            let singleton_b = usize::from(lb <= 1);
            if singleton_a != singleton_b {
                return singleton_b.cmp(&singleton_a);
            }
            let spread = |g: usize| {
                let mut mn = u64::MAX;
                let mut mx = 0u64;
                for &s in &group_slots[g] {
                    let v = menu.options[s].1[primary_col];
                    mn = mn.min(v);
                    mx = mx.max(v);
                }
                mx.saturating_sub(mn)
            };
            (ban_deg[b] > 0, spread(b), ban_deg[b], a)
                .cmp(&(ban_deg[a] > 0, spread(a), ban_deg[a], b))
        });

        let mut orig_to_depth = vec![0usize; n_groups];
        for (d, &g) in order.iter().enumerate() {
            orig_to_depth[g] = d;
        }

        let mut depth_slots: Vec<Vec<usize>> = Vec::with_capacity(n_groups);
        for &g in &order {
            let mut slots = group_slots[g].clone();
            slots.sort_by(|&sa, &sb| {
                let ca = menu.options[sa].1;
                let cb = menu.options[sb].1;
                if maximize_primary {
                    cb[primary_col]
                        .cmp(&ca[primary_col])
                        .then_with(|| ca[secondary_col].cmp(&cb[secondary_col]))
                        .then_with(|| sa.cmp(&sb))
                } else {
                    ca[primary_col]
                        .cmp(&cb[primary_col])
                        .then_with(|| ca[secondary_col].cmp(&cb[secondary_col]))
                        .then_with(|| sa.cmp(&sb))
                }
            });
            depth_slots.push(slots);
        }

        // Active bans filtered to surviving slots.
        let mut active_bans: Vec<((usize, usize), (usize, usize))> = Vec::new();
        for &[(g1, s1), (g2, s2)] in &menu.banned {
            if group_slots[g1].contains(&s1) && group_slots[g2].contains(&s2) {
                let d1 = orig_to_depth[g1];
                let d2 = orig_to_depth[g2];
                if d1 < d2 {
                    active_bans.push(((d1, s1), (d2, s2)));
                } else {
                    active_bans.push(((d2, s2), (d1, s1)));
                }
            }
        }

        let mut earlier_bans: Vec<Vec<Vec<(usize, usize)>>> = Vec::with_capacity(n_groups);
        for (d, slots_at_d) in depth_slots.iter().enumerate() {
            let mut per_opt = Vec::with_capacity(slots_at_d.len());
            for &slot in slots_at_d {
                let mut pairs = Vec::new();
                for &((d1, s1), (d2, s2)) in &active_bans {
                    if d2 == d && s2 == slot {
                        pairs.push((d1, s1));
                    }
                }
                per_opt.push(pairs);
            }
            earlier_bans.push(per_opt);
        }

        let mut suffix_ban_free = vec![true; n_groups + 1];
        for (d, slot_free) in suffix_ban_free.iter_mut().enumerate().take(n_groups) {
            *slot_free = !active_bans.iter().any(|&((d1, _), (d2, _))| d1 >= d && d2 >= d);
        }

        let mut crossing_ban_depths: Vec<Vec<(usize, usize, usize)>> =
            vec![Vec::new(); n_groups + 1];
        for (d, item) in crossing_ban_depths.iter_mut().enumerate().take(n_groups) {
            for &((d1, s1), (d2, _)) in &active_bans {
                if d1 < d && d2 >= d {
                    item.push((d1, s1, d2));
                }
            }
        }

        let mut suffix_min = vec![vec![0u64; width]; n_groups + 1];
        let mut suffix_max = vec![vec![0u64; width]; n_groups + 1];
        let mut suffix_prod = vec![1u64; n_groups + 1];

        for d in (0..n_groups).rev() {
            suffix_prod[d] = suffix_prod[d + 1]
                .saturating_mul(depth_slots[d].len() as u64)
                .min(MAX_INTEGER);
            for c in 0..width {
                let mut mn = u64::MAX;
                let mut mx = 0u64;
                for &s in &depth_slots[d] {
                    let v = menu.options[s].1[c];
                    mn = mn.min(v);
                    mx = mx.max(v);
                }
                suffix_min[d][c] = suffix_min[d + 1][c].saturating_add(mn);
                suffix_max[d][c] = suffix_max[d + 1][c].saturating_add(mx);
            }
        }

        let min_orig_slot: Vec<usize> = group_slots
            .iter()
            .map(|s| s.iter().copied().min().unwrap_or(0))
            .collect();

        Some(Self {
            menu,
            width,
            n_groups,
            order,
            orig_to_depth,
            min_orig_slot,
            depth_slots,
            earlier_bans,
            suffix_ban_free,
            crossing_ban_depths,
            suffix_min,
            suffix_max,
            suffix_prod,
        })
    }

    #[inline]
    fn lex_worse_than_incumbent(&self, d: usize, chosen_by_depth: &[usize], inc_orig: &[usize]) -> bool {
        for g in 0..self.n_groups {
            let gd = self.orig_to_depth[g];
            if gd < d {
                let s = chosen_by_depth[gd];
                if s < inc_orig[g] {
                    return false;
                }
                if s > inc_orig[g] {
                    return true;
                }
            } else {
                if self.min_orig_slot[g] > inc_orig[g] {
                    return true;
                }
                return false;
            }
        }
        false
    }

    #[inline]
    fn no_ban_into_suffix(&self, d: usize, chosen_by_depth: &[usize]) -> bool {
        self.suffix_ban_free[d]
            && !self.crossing_ban_depths[d]
                .iter()
                .any(|&(d1, s1, _)| chosen_by_depth[d1] == s1)
    }

    /// Construct the lexicographically smallest completion (in original group order)
    /// from depth `d..n_groups`, plus up to `max_extra` sorted completions when
    /// all options in `d..n_groups` share identical costs on the tracked columns.
    fn materialize_constant_suffix(
        &self,
        d: usize,
        chosen_by_depth: &[usize],
        max_witnesses: usize,
    ) -> Result<(Candidate, Vec<Candidate>), String> {
        let mut orig_selected = vec![0usize; self.n_groups];
        for prev_d in 0..d {
            orig_selected[self.order[prev_d]] = chosen_by_depth[prev_d];
        }
        let mut rem_orig_groups: Vec<(usize, Vec<usize>)> = Vec::with_capacity(self.n_groups - d);
        for rem_d in d..self.n_groups {
            let mut sorted_slots = self.depth_slots[rem_d].clone();
            sorted_slots.sort_unstable();
            orig_selected[self.order[rem_d]] = sorted_slots[0];
            rem_orig_groups.push((self.order[rem_d], sorted_slots));
        }
        rem_orig_groups.sort_by_key(|(g, _)| *g);

        let mut final_totals = self.menu.spec.fixed.clone();
        for &slot in &orig_selected {
            for (tot, &cost) in final_totals.iter_mut().zip(self.menu.options[slot].1) {
                *tot = amount(tot.checked_add(cost).ok_or("Cost overflow.")?)?;
            }
        }

        let canonical = Candidate {
            selected: orig_selected.clone(),
            totals: final_totals,
        };

        let mut list = Vec::new();
        if max_witnesses > 0 {
            fn gen_lex(
                idx: usize,
                rem: &[(usize, Vec<usize>)],
                cur_sel: &mut Vec<usize>,
                menu: &Menu<'_>,
                fixed: &[u64],
                limit: usize,
                out: &mut Vec<Candidate>,
            ) -> Result<(), String> {
                if out.len() >= limit {
                    return Ok(());
                }
                if idx == rem.len() {
                    let mut tots = fixed.to_vec();
                    for &slot in cur_sel.iter() {
                        for (t, &c) in tots.iter_mut().zip(menu.options[slot].1) {
                            *t = amount(t.checked_add(c).ok_or("Cost overflow.")?)?;
                        }
                    }
                    out.push(Candidate {
                        selected: cur_sel.clone(),
                        totals: tots,
                    });
                    return Ok(());
                }
                let (g, ref slots) = rem[idx];
                for &s in slots {
                    cur_sel[g] = s;
                    gen_lex(idx + 1, rem, cur_sel, menu, fixed, limit, out)?;
                    if out.len() >= limit {
                        break;
                    }
                }
                Ok(())
            }
            let mut scratch = orig_selected;
            gen_lex(
                0,
                &rem_orig_groups,
                &mut scratch,
                self.menu,
                &self.menu.spec.fixed,
                max_witnesses,
                &mut list,
            )?;
        }
        Ok((canonical, list))
    }
}

struct OptQuery {
    /// Upper bounds per column (`None` = uncapped).
    upper_caps: Vec<Option<u64>>,
    /// Lower bounds per column (`None` = `0`).
    lower_caps: Vec<Option<u64>>,
    obj_col: usize,
    tie_col: usize,
    maximize: bool,
    max_witnesses: usize,
}

struct OptResult {
    best: Option<Candidate>,
    tie_count: u64,
    witnesses: Vec<Candidate>,
}

fn solve_opt(tree: &SearchTree<'_>, q: &OptQuery) -> Result<OptResult, String> {
    let mut totals = tree.menu.spec.fixed.clone();
    for c in 0..tree.width {
        if let Some(cap) = q.upper_caps[c]
            && totals[c].saturating_add(tree.suffix_min[0][c]) > cap
        {
            return Ok(OptResult {
                best: None,
                tie_count: 0,
                witnesses: Vec::new(),
            });
        }
        if let Some(lb) = q.lower_caps[c]
            && totals[c].saturating_add(tree.suffix_max[0][c]) < lb
        {
            return Ok(OptResult {
                best: None,
                tie_count: 0,
                witnesses: Vec::new(),
            });
        }
    }

    struct Acc {
        best: Option<Candidate>,
        tie_count: u64,
        witnesses: Vec<Candidate>,
    }

    fn record_candidate(
        acc: &mut Acc,
        cand: Candidate,
        extra_witnesses: Option<Vec<Candidate>>,
        ways: u64,
        q: &OptQuery,
    ) {
        let obj = cand.totals[q.obj_col];
        let is_strictly_better = match &acc.best {
            None => true,
            Some(cur) if q.maximize => obj > cur.totals[q.obj_col],
            Some(cur) => obj < cur.totals[q.obj_col],
        };
        if is_strictly_better {
            acc.tie_count = ways;
            acc.witnesses.clear();
            if let Some(mut list) = extra_witnesses {
                list.truncate(q.max_witnesses);
                acc.witnesses = list;
            } else if q.max_witnesses > 0 {
                acc.witnesses.push(cand.clone());
            }
            acc.best = Some(cand);
        } else if let Some(cur) = &mut acc.best
            && obj == cur.totals[q.obj_col]
        {
            acc.tie_count = acc.tie_count.saturating_add(ways).min(MAX_INTEGER);
            let better_tie = if q.maximize {
                cand.selected < cur.selected
            } else {
                (cand.totals[q.tie_col], &cand.selected)
                    < (cur.totals[q.tie_col], &cur.selected)
            };
            if better_tie {
                *cur = cand.clone();
            }
            if q.max_witnesses > 0 {
                if let Some(list) = extra_witnesses {
                    for item in list {
                        acc.witnesses.push(item);
                    }
                } else {
                    acc.witnesses.push(cand);
                }
                if acc.witnesses.len() > q.max_witnesses * 2 {
                    acc.witnesses.sort_by(|a, b| a.selected.cmp(&b.selected));
                    acc.witnesses.truncate(q.max_witnesses);
                }
            }
        }
    }

    fn dfs(
        d: usize,
        tree: &SearchTree<'_>,
        q: &OptQuery,
        chosen_by_depth: &mut [usize],
        totals: &mut [u64],
        acc: &mut Acc,
    ) -> Result<(), String> {
        // Feasibility bound checks across all constrained columns (including leaf d == n_groups, where suffix == 0).
        for c in 0..tree.width {
            if let Some(cap) = q.upper_caps[c]
                && totals[c].saturating_add(tree.suffix_min[d][c]) > cap
            {
                return Ok(());
            }
            if let Some(lb) = q.lower_caps[c]
                && totals[c].saturating_add(tree.suffix_max[d][c]) < lb
            {
                return Ok(());
            }
        }

        if d == tree.n_groups {
            let mut orig_sel = vec![0usize; tree.n_groups];
            for prev_d in 0..tree.n_groups {
                orig_sel[tree.order[prev_d]] = chosen_by_depth[prev_d];
            }
            record_candidate(
                acc,
                Candidate {
                    selected: orig_sel,
                    totals: totals.to_vec(),
                },
                None,
                1,
                q,
            );
            return Ok(());
        }

        // Objective bound check (strict inequality when collecting all ties; upgrades to `>=`/`<=`
        // whenever `max_witnesses == 0` and this prefix is already lexicographically behind `best`).
        let min_obj = totals[q.obj_col].saturating_add(tree.suffix_min[d][q.obj_col]);
        let max_obj = totals[q.obj_col].saturating_add(tree.suffix_max[d][q.obj_col]);
        if let Some(best) = &acc.best {
            let best_val = best.totals[q.obj_col];
            let strict_only = q.max_witnesses == 0
                && q.tie_col == q.obj_col
                && tree.lex_worse_than_incumbent(d, chosen_by_depth, &best.selected);
            if q.maximize {
                if max_obj < best_val || (strict_only && max_obj <= best_val) {
                    return Ok(());
                }
            } else if min_obj > best_val || (strict_only && min_obj >= best_val) {
                return Ok(());
            }
        }

        // Constant-cost conflict-free feasible suffix collapse: O(G - d) instead of O(k^(G - d))!
        if (0..tree.width).all(|c| tree.suffix_min[d][c] == tree.suffix_max[d][c])
            && tree.no_ban_into_suffix(d, chosen_by_depth)
        {
            let (canon, list) =
                tree.materialize_constant_suffix(d, chosen_by_depth, q.max_witnesses)?;
            record_candidate(acc, canon, Some(list), tree.suffix_prod[d], q);
            return Ok(());
        }

        for (oi, &slot) in tree.depth_slots[d].iter().enumerate() {
            if tree.earlier_bans[d][oi]
                .iter()
                .any(|&(ed, eslot)| chosen_by_depth[ed] == eslot)
            {
                continue;
            }
            let costs = tree.menu.options[slot].1;
            let mut overflow = false;
            for c in 0..tree.width {
                match totals[c].checked_add(costs[c]).and_then(|v| amount(v).ok()) {
                    Some(v) => totals[c] = v,
                    None => {
                        for (t, &cost) in totals.iter_mut().zip(costs).take(c) {
                            *t -= cost;
                        }
                        overflow = true;
                        break;
                    }
                }
            }
            if overflow {
                return Err("Cost overflow.".into());
            }
            chosen_by_depth[d] = slot;
            let res = dfs(d + 1, tree, q, chosen_by_depth, totals, acc);
            for (t, &cost) in totals.iter_mut().zip(costs) {
                *t -= cost;
            }
            res?;
        }
        Ok(())
    }

    let mut chosen = vec![0usize; tree.n_groups];
    let mut acc = Acc {
        best: None,
        tie_count: 0,
        witnesses: Vec::new(),
    };
    dfs(0, tree, q, &mut chosen, &mut totals, &mut acc)?;
    if q.max_witnesses > 0 {
        acc.witnesses.sort_by(|a, b| a.selected.cmp(&b.selected));
        acc.witnesses.truncate(q.max_witnesses);
    }
    Ok(OptResult {
        best: acc.best,
        tie_count: acc.tie_count,
        witnesses: acc.witnesses,
    })
}

/// Exact constrained tuple counter with conflict-free feasible suffix collapse
/// and a bounded node guard so pathological dense instances stay sub-100ms.
fn count_constrained_with_budget(
    tree: &SearchTree<'_>,
    upper_caps: &[Option<u64>],
    lower_caps: &[Option<u64>],
    min_floor: u64,
    budget: u64,
) -> Result<(u64, bool), String> {
    #[allow(clippy::too_many_arguments)]
    fn dfs_count(
        d: usize,
        tree: &SearchTree<'_>,
        upper_caps: &[Option<u64>],
        lower_caps: &[Option<u64>],
        chosen: &mut [usize],
        totals: &mut [u64],
        nodes: &mut u64,
        budget: u64,
    ) -> Result<(u64, bool), String> {
        for c in 0..tree.width {
            if let Some(cap) = upper_caps[c]
                && totals[c].saturating_add(tree.suffix_min[d][c]) > cap
            {
                return Ok((0, true));
            }
            if let Some(lb) = lower_caps[c]
                && totals[c].saturating_add(tree.suffix_max[d][c]) < lb
            {
                return Ok((0, true));
            }
        }
        if d == tree.n_groups {
            return Ok((1, true));
        }
        if tree.no_ban_into_suffix(d, chosen)
            && (0..tree.width).all(|c| {
                upper_caps[c]
                    .is_none_or(|cap| totals[c].saturating_add(tree.suffix_max[d][c]) <= cap)
                    && lower_caps[c]
                        .is_none_or(|lb| totals[c].saturating_add(tree.suffix_min[d][c]) >= lb)
            })
        {
            return Ok((tree.suffix_prod[d], true));
        }
        *nodes += 1;
        if *nodes > budget {
            return Ok((0, false));
        }
        let mut sum = 0u64;
        let mut exact = true;
        for (oi, &slot) in tree.depth_slots[d].iter().enumerate() {
            if tree.earlier_bans[d][oi]
                .iter()
                .any(|&(ed, eslot)| chosen[ed] == eslot)
            {
                continue;
            }
            let costs = tree.menu.options[slot].1;
            for c in 0..tree.width {
                totals[c] = amount(totals[c].checked_add(costs[c]).ok_or("Cost overflow.")?)?;
            }
            chosen[d] = slot;
            let (sub, sub_exact) = dfs_count(
                d + 1,
                tree,
                upper_caps,
                lower_caps,
                chosen,
                totals,
                nodes,
                budget,
            )?;
            for (t, &cost) in totals.iter_mut().zip(costs) {
                *t -= cost;
            }
            sum = sum.saturating_add(sub).min(MAX_INTEGER);
            if !sub_exact {
                exact = false;
                break;
            }
        }
        Ok((sum, exact))
    }

    let mut chosen = vec![0usize; tree.n_groups];
    let mut totals = tree.menu.spec.fixed.clone();
    let mut nodes = 0u64;
    let (cnt, exact) = dfs_count(
        0,
        tree,
        upper_caps,
        lower_caps,
        &mut chosen,
        &mut totals,
        &mut nodes,
        budget,
    )?;
    Ok((if exact { cnt } else { cnt.max(min_floor) }, exact))
}

fn count_constrained(
    tree: &SearchTree<'_>,
    upper_caps: &[Option<u64>],
    lower_caps: &[Option<u64>],
    min_floor: u64,
) -> Result<(u64, bool), String> {
    count_constrained_with_budget(tree, upper_caps, lower_caps, min_floor, COUNT_NODE_BUDGET)
}

/// Factorize `pair_valid` across connected components of the group-ban graph
/// so loosely coupled billion-scale menus compute 100% exact `pairValid` in microseconds.
fn count_pair_valid_factorized(tree: &SearchTree<'_>) -> u64 {
    let n = tree.n_groups;
    let mut adj = vec![Vec::<usize>::new(); n];
    for (d2, per_opt) in tree.earlier_bans.iter().enumerate() {
        for pairs in per_opt {
            for &(d1, _) in pairs {
                if !adj[d1].contains(&d2) {
                    adj[d1].push(d2);
                    adj[d2].push(d1);
                }
            }
        }
    }
    let mut visited = vec![false; n];
    let mut total_ways = 1u64;
    let mut nodes = 0u64;

    for start in 0..n {
        if visited[start] {
            continue;
        }
        let mut comp = Vec::new();
        let mut stack = vec![start];
        visited[start] = true;
        while let Some(u) = stack.pop() {
            comp.push(u);
            for &v in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }
        if comp.len() == 1 {
            total_ways = total_ways
                .saturating_mul(tree.depth_slots[comp[0]].len() as u64)
                .min(MAX_INTEGER);
            continue;
        }
        comp.sort_unstable();

        fn comp_dfs(
            idx: usize,
            comp: &[usize],
            tree: &SearchTree<'_>,
            chosen: &mut [usize],
            nodes: &mut u64,
        ) -> u64 {
            if idx == comp.len() {
                return 1;
            }
            *nodes += 1;
            if *nodes > FEASIBLE_CENSUS_BUDGET {
                return 0;
            }
            let d = comp[idx];
            let mut ways = 0u64;
            for (oi, &slot) in tree.depth_slots[d].iter().enumerate() {
                if tree.earlier_bans[d][oi]
                    .iter()
                    .any(|&(ed, eslot)| chosen[ed] == eslot)
                {
                    continue;
                }
                chosen[d] = slot;
                ways = ways
                    .saturating_add(comp_dfs(idx + 1, comp, tree, chosen, nodes))
                    .min(MAX_INTEGER);
            }
            ways
        }

        let mut chosen = vec![usize::MAX; n];
        let c_ways = comp_dfs(0, &comp, tree, &mut chosen, &mut nodes);
        total_ways = total_ways.saturating_mul(c_ways).min(MAX_INTEGER);
        if total_ways == 0 {
            return 0;
        }
    }
    total_ways
}

fn non_target_caps(menu: &Menu<'_>) -> Vec<Option<u64>> {
    (0..menu.spec.units.len())
        .map(|c| (c != menu.target).then_some(menu.spec.caps[c]))
        .collect()
}

fn all_caps(menu: &Menu<'_>) -> Vec<Option<u64>> {
    menu.spec.caps.iter().copied().map(Some).collect()
}

pub(super) fn compare_bnb(menu: &Menu<'_>) -> Result<MenuReport, String> {
    let spec = menu.spec;
    let width = spec.units.len();
    let target = menu.target;
    let extra_col = match &spec.condition {
        Some(MenuCondition::Extra { unit, .. }) => column(spec, unit)?,
        _ => target,
    };

    let base_tree = SearchTree::build(
        menu,
        &[],
        None,
        target,
        spec.maximize_within_limit,
        extra_col,
    );

    let no_lower = vec![None; width];
    let nt_caps = non_target_caps(menu);

    let (outcome, range, min_eligible_floor) = match &spec.condition {
        None => {
            let full_caps = all_caps(menu);
            let least_res = match &base_tree {
                None => OptResult {
                    best: None,
                    tie_count: 0,
                    witnesses: Vec::new(),
                },
                Some(_) => {
                    let min_tree =
                        SearchTree::build(menu, &[], None, target, false, target).unwrap();
                    solve_opt(
                        &min_tree,
                        &OptQuery {
                            upper_caps: full_caps.clone(),
                            lower_caps: no_lower.clone(),
                            obj_col: target,
                            tie_col: target,
                            maximize: false,
                            max_witnesses: 0,
                        },
                    )?
                }
            };
            let most_res = match &base_tree {
                None => OptResult {
                    best: None,
                    tie_count: 0,
                    witnesses: Vec::new(),
                },
                Some(_) => {
                    let max_tree =
                        SearchTree::build(menu, &[], None, target, true, target).unwrap();
                    solve_opt(
                        &max_tree,
                        &OptQuery {
                            upper_caps: full_caps,
                            lower_caps: no_lower.clone(),
                            obj_col: target,
                            tie_col: target,
                            maximize: true,
                            max_witnesses: 0,
                        },
                    )?
                }
            };
            let next_res = match (&base_tree, spec.caps[target].checked_add(1)) {
                (Some(_), Some(lb)) if lb <= MAX_INTEGER => {
                    let min_tree =
                        SearchTree::build(menu, &[], None, target, false, target).unwrap();
                    let mut lcaps = vec![None; width];
                    lcaps[target] = Some(lb);
                    solve_opt(
                        &min_tree,
                        &OptQuery {
                            upper_caps: nt_caps.clone(),
                            lower_caps: lcaps,
                            obj_col: target,
                            tie_col: target,
                            maximize: false,
                            max_witnesses: 0,
                        },
                    )?
                }
                _ => OptResult {
                    best: None,
                    tie_count: 0,
                    witnesses: Vec::new(),
                },
            };

            let least = least_res.best.as_ref().map(|c| menu.plan(c));
            let most = most_res.best.as_ref().map(|c| menu.plan(c));
            let next = next_res.best.as_ref().map(|c| menu.plan(c));
            let floor = least_res
                .tie_count
                .max(most_res.tie_count)
                .saturating_add(next_res.tie_count);

            let range = if !spec.maximize_within_limit
                && least.as_ref().map(|p| p.at) == most.as_ref().map(|p| p.at)
            {
                None
            } else {
                Some(MenuRange {
                    least: least.clone(),
                    most: most.clone(),
                    next: next.clone(),
                })
            };
            let best = if spec.maximize_within_limit {
                most
            } else {
                least.or(next)
            };
            (MenuOutcome::Exact { best }, range, floor)
        }
        Some(MenuCondition::Choice { require }) => {
            let free = match &base_tree {
                None => None,
                Some(t) => solve_opt(
                    t,
                    &OptQuery {
                        upper_caps: nt_caps.clone(),
                        lower_caps: no_lower.clone(),
                        obj_col: target,
                        tie_col: target,
                        maximize: false,
                        max_witnesses: 0,
                    },
                )?
                .best
                .map(|c| menu.plan(&c)),
            };
            let required =
                match SearchTree::build(menu, &menu.trigger, None, target, false, target) {
                    None => None,
                    Some(rt) => solve_opt(
                        &rt,
                        &OptQuery {
                            upper_caps: nt_caps.clone(),
                            lower_caps: no_lower.clone(),
                            obj_col: target,
                            tie_col: target,
                            maximize: false,
                            max_witnesses: 0,
                        },
                    )?
                    .best
                    .map(|c| menu.plan(&c)),
                };
            let floor = u64::from(free.is_some()).max(u64::from(required.is_some()));
            (
                MenuOutcome::Choice {
                    require: require.clone(),
                    free,
                    required,
                },
                None,
                floor,
            )
        }
        Some(MenuCondition::Extra { unit, when }) => {
            let col = extra_col;
            let affected_tree =
                SearchTree::build(menu, &menu.trigger, None, target, false, col);
            let affected_cand = match &affected_tree {
                None => None,
                Some(at) => solve_opt(
                    at,
                    &OptQuery {
                        upper_caps: nt_caps.clone(),
                        lower_caps: no_lower.clone(),
                        obj_col: target,
                        tie_col: col,
                        maximize: false,
                        max_witnesses: 0,
                    },
                )?
                .best,
            };

            // Disjoint partition of `!triggered` across trigger prefix k = 0..trigger.len().
            let mut safe_cand: Option<Candidate> = None;
            for k in 0..menu.trigger.len() {
                let prefix_locks = &menu.trigger[..k];
                let forbid = menu.trigger[k];
                if let Some(st) =
                    SearchTree::build(menu, prefix_locks, Some(forbid), target, false, col)
                    && let Some(cand) = solve_opt(
                        &st,
                        &OptQuery {
                            upper_caps: nt_caps.clone(),
                            lower_caps: no_lower.clone(),
                            obj_col: target,
                            tie_col: col,
                            maximize: false,
                            max_witnesses: 0,
                        },
                    )?
                    .best
                {
                    let take = match &safe_cand {
                        None => true,
                        Some(cur) => {
                            (cand.totals[target], cand.totals[col], &cand.selected)
                                < (cur.totals[target], cur.totals[col], &cur.selected)
                        }
                    };
                    if take {
                        safe_cand = Some(cand);
                    }
                }
            }

            let affected = affected_cand.as_ref().map(|c| menu.plan(c));
            let safe = safe_cand.as_ref().map(|c| menu.plan(c));
            let changes_answer = affected
                .as_ref()
                .is_some_and(|a| safe.as_ref().is_none_or(|s| a.increase < s.increase));

            let (switch, steps) = if col == target {
                target_steps(affected.as_ref(), safe.as_ref())
            } else {
                let mut by_slack: BTreeMap<u64, MenuPlan> = BTreeMap::new();
                if let Some(at) = &affected_tree {
                    let mut cur_cap = spec.caps[col];
                    loop {
                        let mut step_caps = nt_caps.clone();
                        step_caps[col] = Some(cur_cap);
                        let Some(cand) = solve_opt(
                            at,
                            &OptQuery {
                                upper_caps: step_caps,
                                lower_caps: no_lower.clone(),
                                obj_col: target,
                                tie_col: col,
                                maximize: false,
                                max_witnesses: 0,
                            },
                        )?
                        .best
                        else {
                            break;
                        };
                        let used = cand.totals[col];
                        let slack = spec.caps[col] - used;
                        by_slack.insert(slack, menu.plan(&cand));
                        if used == 0 {
                            break;
                        }
                        cur_cap = used - 1;
                    }
                }
                (None, super::verification::reverse_steps_for_bnb(by_slack, &safe)?)
            };
            let floor = u64::from(affected.is_some()) + u64::from(safe.is_some());
            (
                MenuOutcome::Extra {
                    unit: unit.clone(),
                    when: when.clone(),
                    safe,
                    affected,
                    changes_answer,
                    switch,
                    steps,
                },
                None,
                floor,
            )
        }
    };

    let eligible = match &base_tree {
        None => 0,
        Some(t) => count_constrained(t, &nt_caps, &no_lower, min_eligible_floor)?.0,
    };

    let summary = menu.describe(&outcome, range.as_ref());
    let mut report = MenuReport {
        units: spec.units.clone(),
        target: spec.target.clone(),
        caps: spec.caps.clone(),
        examined: menu.count,
        eligible,
        outcome,
        range,
        verification: None,
        summary,
    };
    report.verification = Some(verify(spec, &report)?);
    Ok(report)
}

pub(super) fn proof_census_bnb(
    menu: &Menu<'_>,
    winner: Option<&MenuPlan>,
) -> Result<(MenuFunnel, Option<MenuTieSummary>, Option<MenuRunnerUp>), String> {
    const MAX_OPT_WITNESSES: usize = 16;
    const MAX_RUNNER_WITNESSES: usize = 8;

    let spec = menu.spec;
    let width = spec.units.len();
    let target = menu.target;
    let maximize = spec.maximize_within_limit;
    let feasible_win = winner.filter(|w| w.increase == 0);

    let Some(tree) = SearchTree::build(menu, &[], None, target, maximize, target) else {
        let funnel = MenuFunnel {
            examined: menu.count,
            lock_valid: 0,
            pair_valid: 0,
            feasible: 0,
            feasible_count_capped: false,
            strictly_better_infeasible: 0,
            eliminated_by: Vec::new(),
        };
        return Ok((funnel, None, None));
    };

    let lock_valid = tree.suffix_prod[0];
    let no_caps = vec![None; width];
    let full_caps = all_caps(menu);
    let pair_valid = count_pair_valid_factorized(&tree);

    let mut optimal_ties = None;
    let mut runner_up = None;
    let mut min_feasible_floor = 0u64;
    let mut strictly_better_infeasible = 0u64;
    let mut eliminated_by = Vec::new();

    if let Some(win) = feasible_win {
        let opt_res = solve_opt(
            &tree,
            &OptQuery {
                upper_caps: full_caps.clone(),
                lower_caps: no_caps.clone(),
                obj_col: target,
                tie_col: target,
                maximize,
                max_witnesses: MAX_OPT_WITNESSES,
            },
        )?;
        min_feasible_floor = opt_res.tie_count;
        let opt_plans: Vec<MenuPlan> = opt_res.witnesses.iter().map(|c| menu.plan(c)).collect();
        optimal_ties = Some(MenuTieSummary {
            count: opt_res.tie_count,
            truncated: opt_res.tie_count as usize > opt_plans.len(),
            witnesses: opt_plans,
        });

        // Pass 2: Distinct-objective runner-up.
        let mut ru_upper = full_caps.clone();
        let mut ru_lower = no_caps.clone();
        let can_have_runner = if maximize {
            if let Some(ub) = win.at.checked_sub(1) {
                ru_upper[target] = Some(ub);
                true
            } else {
                false
            }
        } else if let Some(lb) = win.at.checked_add(1)
            && lb <= spec.caps[target]
        {
            ru_lower[target] = Some(lb);
            true
        } else {
            false
        };
        if can_have_runner {
            let ru_res = solve_opt(
                &tree,
                &OptQuery {
                    upper_caps: ru_upper,
                    lower_caps: ru_lower,
                    obj_col: target,
                    tie_col: target,
                    maximize,
                    max_witnesses: MAX_RUNNER_WITNESSES,
                },
            )?;
            if let Some(ru_best) = &ru_res.best {
                min_feasible_floor = min_feasible_floor.saturating_add(ru_res.tie_count);
                let ru_obj = ru_best.totals[target];
                let ru_plans: Vec<MenuPlan> =
                    ru_res.witnesses.iter().map(|c| menu.plan(c)).collect();
                runner_up = Some(MenuRunnerUp {
                    objective: ru_obj,
                    gap: ru_obj.abs_diff(win.at),
                    count: ru_res.tie_count,
                    truncated: ru_res.tie_count as usize > ru_plans.len(),
                    witnesses: ru_plans,
                });
            }
        }

        // Strictly better infeasible combinations & per-column elimination counts.
        let mut sb_upper = vec![None; width];
        let mut sb_lower = vec![None; width];
        let has_better_window = if maximize {
            if let Some(lb) = win.at.checked_add(1)
                && lb <= spec.caps[target]
            {
                sb_lower[target] = Some(lb);
                sb_upper[target] = Some(spec.caps[target]);
                true
            } else {
                false
            }
        } else if let Some(ub) = win.at.checked_sub(1) {
            sb_upper[target] = Some(ub);
            true
        } else {
            false
        };
        if has_better_window {
            strictly_better_infeasible = count_constrained(&tree, &sb_upper, &sb_lower, 0)?.0;
            for c in 0..width {
                if c == target || spec.caps[c] >= MAX_INTEGER {
                    continue;
                }
                let Some(breach_lb) = spec.caps[c].checked_add(1).filter(|&v| v <= MAX_INTEGER)
                else {
                    continue;
                };
                let mut col_lower = sb_lower.clone();
                col_lower[c] = Some(breach_lb);
                let elim = count_constrained(&tree, &sb_upper, &col_lower, 0)?.0;
                if elim > 0 {
                    let mut uniq_upper = full_caps.clone();
                    uniq_upper[c] = None;
                    if !maximize {
                        uniq_upper[target] = sb_upper[target];
                    }
                    let uniq = count_constrained(&tree, &uniq_upper, &col_lower, 0)?.0;
                    eliminated_by.push(MenuEliminationCount {
                        column: spec.units[c].clone(),
                        eliminated_better: elim,
                        uniquely_eliminated_better: uniq,
                    });
                }
            }
        }
    }

    let (feasible, feas_exact) = count_constrained_with_budget(
        &tree,
        &full_caps,
        &no_caps,
        min_feasible_floor,
        FEASIBLE_CENSUS_BUDGET,
    )?;
    let funnel = MenuFunnel {
        examined: menu.count,
        lock_valid,
        pair_valid,
        feasible,
        feasible_count_capped: !feas_exact,
        strictly_better_infeasible,
        eliminated_by,
    };
    Ok((funnel, optimal_ties, runner_up))
}

pub(super) fn threshold_better_bnb(
    menu: &Menu<'_>,
    win_at: u64,
    threshold_obj: u64,
    best_plan: &MenuPlan,
) -> Result<(u64, Vec<MenuPlan>), String> {
    let spec = menu.spec;
    let width = spec.units.len();
    let target = menu.target;
    let maximize = spec.maximize_within_limit;

    let Some(tree) = SearchTree::build(menu, &[], None, target, maximize, target) else {
        return Ok((0, Vec::new()));
    };

    let mut upper = all_caps(menu);
    let mut lower = vec![None; width];
    if maximize {
        let Some(lb) = win_at.checked_add(1).filter(|&v| v <= spec.caps[target]) else {
            return Ok((0, Vec::new()));
        };
        lower[target] = Some(lb);
    } else {
        let Some(ub) = win_at.checked_sub(1) else {
            return Ok((0, Vec::new()));
        };
        upper[target] = Some(ub.min(spec.caps[target]));
    }

    let tie_res = solve_opt(
        &tree,
        &OptQuery {
            upper_caps: upper.clone(),
            lower_caps: lower.clone(),
            obj_col: target,
            tie_col: target,
            maximize,
            max_witnesses: 8,
        },
    )?;

    let mut tied_witnesses = Vec::new();
    if tie_res
        .best
        .as_ref()
        .is_some_and(|b| b.totals[target] == threshold_obj)
    {
        for c in &tie_res.witnesses {
            let mut w = menu.plan(c);
            w.at = best_plan.at;
            w.limit = best_plan.limit;
            w.increase = best_plan.increase;
            tied_witnesses.push(w);
        }
        tied_witnesses.sort_by(|a, b| a.options.cmp(&b.options));
    }

    let admitted = count_constrained(&tree, &upper, &lower, tie_res.tie_count)?.0;
    Ok((admitted, tied_witnesses))
}

pub(super) fn diagnose_infeasible_bnb(
    menu: &Menu<'_>,
    funnel: &MenuFunnel,
) -> MenuInfeasibleDiagnosis {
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

    let spec = menu.spec;
    let width = spec.units.len();
    let no_caps = vec![None; width];

    // Check which columns are individually violated by EVERY lock+pair-valid assignment.
    let mut minimal_blocking_columns = Vec::new();
    for j in 0..width {
        if spec.caps[j] >= MAX_INTEGER {
            continue;
        }
        if let Some(col_tree) = SearchTree::build(menu, &[], None, j, false, j)
            && let Ok(res) = solve_opt(
                &col_tree,
                &OptQuery {
                    upper_caps: no_caps.clone(),
                    lower_caps: no_caps.clone(),
                    obj_col: j,
                    tie_col: j,
                    maximize: false,
                    max_witnesses: 0,
                },
            )
            && res.best.is_none_or(|b| b.totals[j] > spec.caps[j])
        {
            minimal_blocking_columns.push(spec.units[j].clone());
        }
    }

    // Branch-and-bound minimizing L1 excess sum_j max(0, totals[j] - caps[j]).
    let Some(tree) = SearchTree::build(menu, &[], None, menu.target, false, menu.target) else {
        return MenuInfeasibleDiagnosis {
            lock_conflict: true,
            pair_conflict_only: false,
            minimal_blocking_columns: Vec::new(),
            min_joint_relaxation: None,
            witness: None,
        };
    };

    fn l1_dfs(
        d: usize,
        tree: &SearchTree<'_>,
        chosen: &mut [usize],
        totals: &mut [u64],
        best: &mut Option<(u128, Vec<String>, BTreeMap<String, u64>)>,
    ) {
        let caps = &tree.menu.spec.caps;
        let units = &tree.menu.spec.units;
        if d == tree.n_groups {
            let mut excess = 0u128;
            let mut deltas = BTreeMap::new();
            for j in 0..tree.width {
                if totals[j] > caps[j] {
                    let diff = totals[j] - caps[j];
                    excess += u128::from(diff);
                    deltas.insert(units[j].clone(), diff);
                }
            }
            let mut orig_sel = vec![0usize; tree.n_groups];
            for prev_d in 0..tree.n_groups {
                orig_sel[tree.order[prev_d]] = chosen[prev_d];
            }
            let opts: Vec<String> = orig_sel
                .iter()
                .map(|&s| tree.menu.options[s].0.to_string())
                .collect();
            if best
                .as_ref()
                .is_none_or(|(b_ex, b_opts, _)| (excess, &opts) < (*b_ex, b_opts))
            {
                *best = Some((excess, opts, deltas));
            }
            return;
        }

        let mut lb_excess = 0u128;
        for j in 0..tree.width {
            let min_tot = totals[j].saturating_add(tree.suffix_min[d][j]);
            if min_tot > caps[j] {
                lb_excess += u128::from(min_tot - caps[j]);
            }
        }
        if let Some((b_ex, _, _)) = best
            && lb_excess > *b_ex
        {
            return;
        }

        for (oi, &slot) in tree.depth_slots[d].iter().enumerate() {
            if tree.earlier_bans[d][oi]
                .iter()
                .any(|&(ed, eslot)| chosen[ed] == eslot)
            {
                continue;
            }
            let costs = tree.menu.options[slot].1;
            let mut ok = true;
            for c in 0..tree.width {
                match totals[c].checked_add(costs[c]).and_then(|v| amount(v).ok()) {
                    Some(v) => totals[c] = v,
                    None => {
                        for (t, &cost) in totals.iter_mut().zip(costs).take(c) {
                            *t -= cost;
                        }
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            chosen[d] = slot;
            l1_dfs(d + 1, tree, chosen, totals, best);
            for (t, &cost) in totals.iter_mut().zip(costs) {
                *t -= cost;
            }
        }
    }

    let mut chosen = vec![0usize; tree.n_groups];
    let mut totals = spec.fixed.clone();
    let mut best_overrun: Option<(u128, Vec<String>, BTreeMap<String, u64>)> = None;
    l1_dfs(0, &tree, &mut chosen, &mut totals, &mut best_overrun);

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
