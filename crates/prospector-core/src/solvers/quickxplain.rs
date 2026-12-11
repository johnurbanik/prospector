//! Ulrich Junker's QUICKXPLAIN (AAAI 2004): Preferred Minimal Conflict Finder, plus
//! Minimal Correction Subsets (MCS) / relaxation enumeration, wired directly into the unified
//! Kernel-1 [`ConstraintStore`] so a single call explains conflicts that cross Morphology,
//! Argumentation, Resource Borders and Temporal constraints.
//!
//! The generic functions work over any monotonic feasibility oracle `is_consistent(&[C]) -> bool`
//! in O(k * log(n / k)) oracle checks (QuickXplain) and O(n) checks (linear MCS).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::solvers::constraint_store::{ConstraintDomain, ConstraintId, ConstraintStore};

/// Return the unique <_{antilex}-preferred minimal conflict subset of `prioritized_constraints`.
///
/// `prioritized_constraints` is ordered from MOST important (`[0]`) to LEAST important (`[n-1]`).
pub fn quickxplain<C, F>(
    background: &[C],
    prioritized_constraints: &[C],
    is_consistent: &mut F,
) -> Result<Vec<C>, &'static str>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if prioritized_constraints.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = Vec::with_capacity(background.len() + prioritized_constraints.len());
    all.extend_from_slice(background);
    all.extend_from_slice(prioritized_constraints);
    if is_consistent(&all) {
        return Ok(Vec::new());
    }
    if !is_consistent(background) {
        return Err("Background constraints B are already inconsistent.");
    }
    Ok(qx_rec(
        background,
        background,
        prioritized_constraints,
        is_consistent,
    ))
}

fn qx_rec<C, F>(b: &[C], delta: &[C], c: &[C], is_consistent: &mut F) -> Vec<C>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if !delta.is_empty() && !is_consistent(b) {
        return Vec::new();
    }
    if c.len() == 1 {
        return c.to_vec();
    }

    let mid = c.len() / 2;
    let (c1, c2) = c.split_at(mid);

    let mut b_plus_c1 = Vec::with_capacity(b.len() + c1.len());
    b_plus_c1.extend_from_slice(b);
    b_plus_c1.extend_from_slice(c1);
    let delta2 = qx_rec(&b_plus_c1, c1, c2, is_consistent);

    let mut b_plus_d2 = Vec::with_capacity(b.len() + delta2.len());
    b_plus_d2.extend_from_slice(b);
    b_plus_d2.extend_from_slice(&delta2);
    let mut delta1 = qx_rec(&b_plus_d2, &delta2, c1, is_consistent);

    delta1.extend(delta2);
    delta1
}

/// Preferred Minimal Correction Subset via the linear "grow" algorithm: greedily keep each
/// constraint (most important first) whenever it stays consistent with everything kept so far.
/// The removed constraints form a subset-minimal correction set whose complement is the
/// lexicographically-preferred maximal satisfiable subset.
pub fn minimal_correction_subset<C, F>(
    background: &[C],
    prioritized_constraints: &[C],
    is_consistent: &mut F,
) -> Result<Vec<C>, &'static str>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if !is_consistent(background) {
        return Err("Background constraints B are already inconsistent.");
    }
    let mut all = background.to_vec();
    all.extend_from_slice(prioritized_constraints);
    if is_consistent(&all) {
        return Ok(Vec::new());
    }
    let mut kept = background.to_vec();
    let mut mcs = Vec::new();
    for c in prioritized_constraints {
        kept.push(c.clone());
        if !is_consistent(&kept) {
            kept.pop();
            mcs.push(c.clone());
        }
    }
    Ok(mcs)
}

/// Enumerate subset-minimal relaxations (correction sets) by increasing cardinality up to
/// `max_size`, returning at most `limit`. Within one cardinality, relaxations that drop
/// LESS important constraints are listed first.
pub fn enumerate_relaxations<C, F>(
    background: &[C],
    prioritized_constraints: &[C],
    max_size: usize,
    limit: usize,
    is_consistent: &mut F,
) -> Result<Vec<Vec<C>>, &'static str>
where
    C: Clone,
    F: FnMut(&[C]) -> bool,
{
    if !is_consistent(background) {
        return Err("Background constraints B are already inconsistent.");
    }
    let n = prioritized_constraints.len();
    let mut all = background.to_vec();
    all.extend_from_slice(prioritized_constraints);
    if is_consistent(&all) || limit == 0 {
        return Ok(Vec::new());
    }
    // Position p in the enumeration maps to constraint index n-1-p (least important first).
    let mut found: Vec<BTreeSet<usize>> = Vec::new();
    'sizes: for k in 1..=max_size.min(n) {
        let mut combo: Vec<usize> = (0..k).collect();
        loop {
            let removed: BTreeSet<usize> = combo.iter().map(|&p| n - 1 - p).collect();
            if !found.iter().any(|f| f.is_subset(&removed)) {
                let mut cand = background.to_vec();
                cand.extend(
                    prioritized_constraints
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !removed.contains(i))
                        .map(|(_, c)| c.clone()),
                );
                if is_consistent(&cand) {
                    found.push(removed);
                    if found.len() >= limit {
                        break 'sizes;
                    }
                }
            }
            // advance combination
            let mut i = k;
            loop {
                if i == 0 {
                    continue 'sizes;
                }
                i -= 1;
                if combo[i] < n - k + i {
                    combo[i] += 1;
                    for j in (i + 1)..k {
                        combo[j] = combo[j - 1] + 1;
                    }
                    break;
                }
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|set| {
            set.into_iter()
                .map(|i| prioritized_constraints[i].clone())
                .collect()
        })
        .collect())
}

// ------------------------------------------------------------ store-backed wrappers

/// QuickXplain directly over the unified constraint store.
pub fn quickxplain_store(
    store: &ConstraintStore,
    background: &[ConstraintId],
    prioritized: &[ConstraintId],
) -> Result<Vec<ConstraintId>, String> {
    store.validate_ids(background)?;
    store.validate_ids(prioritized)?;
    quickxplain(background, prioritized, &mut |s| store.is_consistent(s)).map_err(str::to_string)
}

/// Preferred MCS directly over the unified constraint store.
pub fn minimal_correction_subset_store(
    store: &ConstraintStore,
    background: &[ConstraintId],
    prioritized: &[ConstraintId],
) -> Result<Vec<ConstraintId>, String> {
    store.validate_ids(background)?;
    store.validate_ids(prioritized)?;
    minimal_correction_subset(background, prioritized, &mut |s| store.is_consistent(s))
        .map_err(str::to_string)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictMember {
    pub id: ConstraintId,
    pub label: String,
    pub domain: ConstraintDomain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossDomainExplanation {
    /// Preferred minimal conflict (QuickXplain).
    pub conflict: Vec<ConflictMember>,
    /// Distinct domains touched by the conflict.
    pub domains: Vec<ConstraintDomain>,
    pub cross_domain: bool,
    /// Preferred minimal correction subset (drop these to restore feasibility).
    pub preferred_relaxation: Vec<ConflictMember>,
    /// Further minimal relaxations (smallest first), excluding the preferred one.
    pub alternative_relaxations: Vec<Vec<ConflictMember>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainOptions {
    pub max_relaxation_size: usize,
    pub max_alternatives: usize,
}

impl Default for ExplainOptions {
    fn default() -> Self {
        Self {
            max_relaxation_size: 2,
            max_alternatives: 5,
        }
    }
}

pub fn describe(store: &ConstraintStore, ids: &[ConstraintId]) -> Vec<ConflictMember> {
    ids.iter()
        .filter_map(|id| store.constraint(id))
        .map(|c| ConflictMember {
            id: c.id.clone(),
            label: c.label.clone(),
            domain: c.kind.domain(),
        })
        .collect()
}

/// One call: preferred minimal conflict + preferred MCS + alternative relaxations.
/// Returns `Ok(None)` when `background + prioritized` is already consistent.
pub fn explain_cross_domain(
    store: &ConstraintStore,
    background: &[ConstraintId],
    prioritized: &[ConstraintId],
    opts: ExplainOptions,
) -> Result<Option<CrossDomainExplanation>, String> {
    let conflict = quickxplain_store(store, background, prioritized)?;
    if conflict.is_empty() {
        return Ok(None);
    }
    let mcs = minimal_correction_subset_store(store, background, prioritized)?;
    let mcs_set: BTreeSet<&ConstraintId> = mcs.iter().collect();
    let alternatives = enumerate_relaxations(
        background,
        prioritized,
        opts.max_relaxation_size,
        opts.max_alternatives + 1,
        &mut |s| store.is_consistent(s),
    )
    .map_err(str::to_string)?
    .into_iter()
    .filter(|r| r.iter().collect::<BTreeSet<_>>() != mcs_set)
    .take(opts.max_alternatives)
    .map(|r| describe(store, &r))
    .collect();

    let members = describe(store, &conflict);
    let domains: Vec<ConstraintDomain> = members
        .iter()
        .map(|m| m.domain)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(Some(CrossDomainExplanation {
        cross_domain: domains.len() > 1,
        domains,
        conflict: members,
        preferred_relaxation: describe(store, &mcs),
        alternative_relaxations: alternatives,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn budget_oracle() -> (BTreeMap<&'static str, i32>, Vec<&'static str>) {
        let costs = BTreeMap::from([
            ("rho1", 500),
            ("rho2", 500),
            ("rho3", 800),
            ("rho4", 500),
            ("rho5", 2600),
        ]);
        (costs, vec!["rho3", "rho1", "rho2", "rho5", "rho4"])
    }

    #[test]
    fn mcs_keeps_most_important_constraints() {
        let (costs, ordered) = budget_oracle();
        let mut ok = |s: &[&str]| s.iter().map(|k| costs[k]).sum::<i32>() <= 3000;
        let mcs = minimal_correction_subset(&[], &ordered, &mut ok).unwrap();
        // keep rho3, rho1, rho2 (1800); rho5 would exceed -> dropped; rho4 fits (2300).
        assert_eq!(mcs, vec!["rho5"]);
    }

    #[test]
    fn relaxations_are_subset_minimal_and_sorted_by_size() {
        let (costs, ordered) = budget_oracle();
        let mut ok = |s: &[&str]| s.iter().map(|k| costs[k]).sum::<i32>() <= 3000;
        let rel = enumerate_relaxations(&[], &ordered, 3, 10, &mut ok).unwrap();
        assert_eq!(rel[0], vec!["rho5"]);
        // every other relaxation avoids dropping rho5 and needs >= 2 drops (total 4900 - 3000).
        for r in &rel[1..] {
            assert!(!r.contains(&"rho5"));
            assert!(r.len() >= 2);
        }
        for (i, a) in rel.iter().enumerate() {
            for (j, b) in rel.iter().enumerate() {
                if i != j {
                    assert!(!a.iter().all(|x| b.contains(x)), "{a:?} subset of {b:?}");
                }
            }
        }
    }

    #[test]
    fn consistent_inputs_need_no_relaxation() {
        let mut ok = |_: &[u8]| true;
        assert!(minimal_correction_subset(&[], &[1, 2], &mut ok).unwrap().is_empty());
        assert!(enumerate_relaxations(&[], &[1, 2], 2, 5, &mut ok).unwrap().is_empty());
        let mut never = |_: &[u8]| false;
        assert!(minimal_correction_subset(&[1], &[2], &mut never).is_err());
    }
}
