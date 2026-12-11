//! General Morphological Analysis (Zwicky Box) & Ritchey Two-Stage Cross-Consistency Assessment.
//!
//! Grounded in:
//! - Tom Ritchey (2006) "General Morphological Analysis": Strictly separate Logical & Empirical
//!   cross-consistency (what is *possible*) from Normative preferences (what is *desirable*).
//! - Raudberget (2012) Set-Based Concurrent Engineering (SBCE).

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};

/// A blocked pair of (dimension, option) literals for cross-consistency pruning.
type BlockedPair<'a> = ((&'a str, &'a str), (&'a str, &'a str));

/// Active pairwise and n-ary incompatibilities for one propagation pass.
struct ActiveRules<'a> {
    pairs: BTreeSet<BlockedPair<'a>>,
    nary: Vec<Vec<(&'a str, &'a str)>>,
}

impl<'a> ActiveRules<'a> {
    fn conflicts(&self, current: &[(&str, &str)], cand: (&str, &str)) -> bool {
        let pair_hit = self.pairs.iter().any(|(a, b)| {
            (a.0 == cand.0 && a.1 == cand.1 && current.iter().any(|c| c.0 == b.0 && c.1 == b.1))
                || (b.0 == cand.0 && b.1 == cand.1 && current.iter().any(|c| c.0 == a.0 && c.1 == a.1))
        });
        pair_hit
            || self.nary.iter().any(|ng| {
                ng.iter().any(|lit| lit.0 == cand.0 && lit.1 == cand.1)
                    && ng.iter().all(|lit| {
                        (lit.0 == cand.0 && lit.1 == cand.1)
                            || current.iter().any(|c| c.0 == lit.0 && c.1 == lit.1)
                    })
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsistencyLayer {
    Logical,
    Empirical,
    Normative,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorphologicalDimension {
    pub id: String,
    pub label: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossConsistencyRule {
    pub dim_a: String,
    pub opt_a: String,
    pub dim_b: String,
    pub opt_b: String,
    pub layer: ConsistencyLayer,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorphologicalPropagationResult {
    pub total_formal_configurations: usize,
    /// Exact surviving count, or `usize::MAX` when `count_capped` is set.
    pub surviving_count: usize,
    /// True when a connected component exceeded the exact-enumeration limit,
    /// so `surviving_count` is a sentinel rather than an enumerated count.
    /// Brave/cautious sets are still exact (computed per-option via SAT search).
    #[serde(default)]
    pub count_capped: bool,
    /// Options appearing in AT LEAST ONE consistent configuration (brave consequences).
    pub brave_viable_options: BTreeMap<String, Vec<String>>,
    /// Options required across ALL surviving configurations (cautious consequences).
    pub cautious_forced_options: BTreeMap<String, Vec<String>>,
}

/// Formal-configuration product at or below which exact enumeration is used
/// per connected component. Larger components are counted component-wise and,
/// if a single component still exceeds this, reported as capped instead of
/// hanging (the field sizes the ADR allows are far beyond naive enumeration).
pub const EXACT_ENUMERATION_LIMIT: usize = 65_536;

/// Bounded configuration count for a morphological field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorphologyCount {
    pub total_formal_configurations: usize,
    /// Exact surviving count, or `usize::MAX` when `count_capped` is set.
    pub surviving_count: usize,
    pub count_capped: bool,
}

/// Reference to one option of one morphological dimension.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChoiceRef {
    pub dimension: String,
    pub option: String,
}

/// n-ary cross-consistency rule: the listed options may not all be chosen together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NaryIncompatibility {
    pub options: Vec<ChoiceRef>,
    pub layer: ConsistencyLayer,
    #[serde(default)]
    pub reason: String,
}

/// Additive draw an option places on a global resource border (credal `[lower, upper]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionCost {
    #[serde(alias = "dimension_id")]
    pub dimension: String,
    #[serde(alias = "option_id")]
    pub option: String,
    pub border_id: String,
    pub lower: f64,
    pub upper: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MorphologicalField {
    pub dimensions: Vec<MorphologicalDimension>,
    #[serde(default)]
    pub incompatibilities: Vec<CrossConsistencyRule>,
}

/// Workspace-level extensions of the Zwicky box consumed by the unified constraint store:
/// commitments, higher-order incompatibilities and per-option resource-border draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MorphologyCommitments {
    /// Commitments already made: dimension id -> locked option.
    #[serde(default)]
    pub locked: BTreeMap<String, String>,
    /// Higher-order (n-ary) incompatibilities.
    #[serde(default)]
    pub nogoods: Vec<NaryIncompatibility>,
    /// Per-option resource-border draws (Simonian bordered block-diagonal coupling).
    #[serde(default)]
    pub option_costs: Vec<OptionCost>,
}

impl MorphologicalField {
    /// Compute brave (viable) and cautious (forced) option sets via backtracking search.
    ///
    /// By default (`include_normative = false`), enforces Ritchey's Rule: only Logical and
    /// Empirical incompatibilities prune the design space.
    pub fn propagate(
        &self,
        locked_drivers: &BTreeMap<String, String>,
        include_normative: bool,
    ) -> MorphologicalPropagationResult {
        self.propagate_with(locked_drivers, include_normative, &[])
    }

    /// [`Self::propagate`] additionally honoring higher-order (n-ary) incompatibilities.
    ///
    /// Small fields are enumerated exactly. Large fields (formal product above
    /// [`EXACT_ENUMERATION_LIMIT`]) take a bounded path: brave/cautious sets come
    /// from per-option SAT searches and the surviving count from component-wise
    /// counting, so e.g. a 25x3 or 40x2 field answers in milliseconds instead of
    /// enumerating billions of configurations. A single oversized connected
    /// component is reported capped (`count_capped`, sentinel count).
    pub fn propagate_with(
        &self,
        locked_drivers: &BTreeMap<String, String>,
        include_normative: bool,
        nogoods: &[NaryIncompatibility],
    ) -> MorphologicalPropagationResult {
        let rules = self.active_rules(include_normative, nogoods);
        let total_formal = self.total_formal_configurations();
        let domains = self.domains_for(locked_drivers);
        let dim_ids: Vec<&str> = self.dimensions.iter().map(|d| d.id.as_str()).collect();

        if total_formal > EXACT_ENUMERATION_LIMIT {
            return self.propagate_bounded(&dim_ids, &domains, &rules, total_formal);
        }

        struct DfsState<'a> {
            brave: BTreeMap<&'a str, BTreeSet<&'a str>>,
            cautious: Option<BTreeMap<&'a str, BTreeSet<&'a str>>>,
            surviving: usize,
        }
        let mut state = DfsState {
            brave: self
                .dimensions
                .iter()
                .map(|d| (d.id.as_str(), BTreeSet::new()))
                .collect(),
            cautious: None,
            surviving: 0,
        };
        let mut current: Vec<(&str, &str)> = Vec::with_capacity(self.dimensions.len());

        fn dfs<'a>(
            idx: usize,
            domains: &'a [Vec<String>],
            dim_ids: &[&'a str],
            rules: &ActiveRules<'_>,
            current: &mut Vec<(&'a str, &'a str)>,
            state: &mut DfsState<'a>,
        ) {
            if idx == domains.len() {
                state.surviving += 1;
                for &(dim, opt) in current.iter() {
                    if let Some(set) = state.brave.get_mut(dim) {
                        set.insert(opt);
                    }
                }
                if state.cautious.is_none() {
                    let mut map = BTreeMap::new();
                    for &(dim, opt) in current.iter() {
                        let mut s = BTreeSet::new();
                        s.insert(opt);
                        map.insert(dim, s);
                    }
                    state.cautious = Some(map);
                } else if let Some(map) = state.cautious.as_mut() {
                    for &(dim, opt) in current.iter() {
                        if let Some(set) = map.get_mut(dim) {
                            set.retain(|&existing| existing == opt);
                        }
                    }
                }
                return;
            }

            for opt in &domains[idx] {
                let cand = (dim_ids[idx], opt.as_str());
                if !rules.conflicts(current, cand) {
                    current.push(cand);
                    dfs(idx + 1, domains, dim_ids, rules, current, state);
                    current.pop();
                }
            }
        }

        dfs(
            0,
            &domains,
            &dim_ids,
            &rules,
            &mut current,
            &mut state,
        );
        let DfsState {
            brave,
            cautious,
            surviving,
        } = state;

        let brave_viable_options = self
            .dimensions
            .iter()
            .map(|d| {
                let opts = d
                    .options
                    .iter()
                    .filter(|o| brave[d.id.as_str()].contains(o.as_str()))
                    .cloned()
                    .collect();
                (d.id.clone(), opts)
            })
            .collect();

        let cautious_forced_options = self
            .dimensions
            .iter()
            .map(|d| {
                let opts = d
                    .options
                    .iter()
                    .filter(|o| {
                        cautious
                            .as_ref()
                            .and_then(|m| m.get(d.id.as_str()))
                            .is_some_and(|s| s.contains(o.as_str()))
                    })
                    .cloned()
                    .collect();
                (d.id.clone(), opts)
            })
            .collect();

        MorphologicalPropagationResult {
            total_formal_configurations: total_formal,
            surviving_count: surviving,
            count_capped: false,
            brave_viable_options,
            cautious_forced_options,
        }
    }

    fn active_rules<'a>(
        &'a self,
        include_normative: bool,
        nogoods: &'a [NaryIncompatibility],
    ) -> ActiveRules<'a> {
        let mut blocked: BTreeSet<BlockedPair<'a>> = BTreeSet::new();
        for rule in &self.incompatibilities {
            let active = match rule.layer {
                ConsistencyLayer::Logical | ConsistencyLayer::Empirical => true,
                ConsistencyLayer::Normative => include_normative,
            };
            if active {
                let a = (rule.dim_a.as_str(), rule.opt_a.as_str());
                let b = (rule.dim_b.as_str(), rule.opt_b.as_str());
                blocked.insert((a, b));
                blocked.insert((b, a));
            }
        }
        let nary = nogoods
            .iter()
            .filter(|ng| include_normative || ng.layer != ConsistencyLayer::Normative)
            .map(|ng| {
                ng.options
                    .iter()
                    .map(|c| (c.dimension.as_str(), c.option.as_str()))
                    .collect()
            })
            .collect();
        ActiveRules {
            pairs: blocked,
            nary,
        }
    }

    fn domains_for(&self, locked_drivers: &BTreeMap<String, String>) -> Vec<Vec<String>> {
        self.dimensions
            .iter()
            .map(|d| {
                if let Some(locked) = locked_drivers.get(&d.id) {
                    vec![locked.clone()]
                } else {
                    d.options.clone()
                }
            })
            .collect()
    }

    fn total_formal_configurations(&self) -> usize {
        self.dimensions
            .iter()
            .fold(1usize, |acc, d| acc.saturating_mul(d.options.len().max(1)))
    }

    /// Bounded exact count of surviving configurations for this field.
    ///
    /// Counting decomposes over connected components of the rule graph and
    /// enumerates only within a component, so unconstrained or lightly coupled
    /// large fields (25x3, 40x2, ...) count in milliseconds. A single component
    /// whose formal product exceeds [`EXACT_ENUMERATION_LIMIT`] is reported
    /// capped (`surviving_count == usize::MAX`, `count_capped == true`)
    /// instead of enumerating it.
    pub fn count_configurations(
        &self,
        include_normative: bool,
        nogoods: &[NaryIncompatibility],
    ) -> MorphologyCount {
        let rules = self.active_rules(include_normative, nogoods);
        let domains = self.domains_for(&BTreeMap::new());
        let dim_ids: Vec<&str> = self.dimensions.iter().map(|d| d.id.as_str()).collect();
        let (surviving_count, count_capped) = Self::count_domains(&dim_ids, &domains, &rules);
        MorphologyCount {
            total_formal_configurations: self.total_formal_configurations(),
            surviving_count,
            count_capped,
        }
    }

    fn propagate_bounded(
        &self,
        dim_ids: &[&str],
        domains: &[Vec<String>],
        rules: &ActiveRules<'_>,
        total_formal: usize,
    ) -> MorphologicalPropagationResult {
        let mut brave: BTreeMap<&str, BTreeSet<&str>> = self
            .dimensions
            .iter()
            .map(|d| (d.id.as_str(), BTreeSet::new()))
            .collect();
        for (pos, dom) in domains.iter().enumerate() {
            let dim_id = dim_ids[pos];
            for (oi, opt) in dom.iter().enumerate() {
                if Self::exists_completion(dim_ids, domains, rules, Some((pos, oi)))
                    && let Some(set) = brave.get_mut(dim_id)
                {
                    set.insert(opt.as_str());
                }
            }
        }
        let brave_viable_options = self
            .dimensions
            .iter()
            .map(|d| {
                let opts = d
                    .options
                    .iter()
                    .filter(|o| brave[d.id.as_str()].contains(o.as_str()))
                    .cloned()
                    .collect();
                (d.id.clone(), opts)
            })
            .collect();
        let cautious_forced_options = self
            .dimensions
            .iter()
            .map(|d| {
                let set = &brave[d.id.as_str()];
                let opts = if set.len() == 1 {
                    d.options
                        .iter()
                        .filter(|o| set.contains(o.as_str()))
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                (d.id.clone(), opts)
            })
            .collect();
        let (surviving_count, count_capped) = Self::count_domains(dim_ids, domains, rules);
        MorphologicalPropagationResult {
            total_formal_configurations: total_formal,
            surviving_count,
            count_capped,
            brave_viable_options,
            cautious_forced_options,
        }
    }

    /// SAT check: can every dimension be assigned consistently with `rules`
    /// (and an optional preset option index)? Forward-checking backtracking
    /// search that stops at the first completion; never enumerates all of them.
    fn exists_completion(
        dim_ids: &[&str],
        domains: &[Vec<String>],
        rules: &ActiveRules<'_>,
        preset: Option<(usize, usize)>,
    ) -> bool {
        fn rec<'a>(
            dim_ids: &[&'a str],
            domains: &'a [Vec<String>],
            rules: &ActiveRules<'_>,
            assignment: &mut [Option<usize>],
        ) -> bool {
            let current: Vec<(&str, &str)> = assignment
                .iter()
                .enumerate()
                .filter_map(|(d, chosen)| chosen.map(|o| (dim_ids[d], domains[d][o].as_str())))
                .collect();
            let mut best: Option<(usize, Vec<usize>)> = None;
            for dim in 0..domains.len() {
                if assignment[dim].is_some() {
                    continue;
                }
                let cands: Vec<usize> = (0..domains[dim].len())
                    .filter(|&o| !rules.conflicts(&current, (dim_ids[dim], domains[dim][o].as_str())))
                    .collect();
                if cands.is_empty() {
                    return false;
                }
                if best.as_ref().is_none_or(|(_, b)| cands.len() < b.len()) {
                    best = Some((dim, cands));
                }
            }
            let Some((dim, cands)) = best else {
                return true;
            };
            for cand in cands {
                assignment[dim] = Some(cand);
                if rec(dim_ids, domains, rules, assignment) {
                    assignment[dim] = None;
                    return true;
                }
                assignment[dim] = None;
            }
            false
        }

        let mut assignment = vec![None; domains.len()];
        if let Some((dim, oi)) = preset {
            assignment[dim] = Some(oi);
        }
        rec(dim_ids, domains, rules, &mut assignment)
    }

    /// Exact surviving count via component decomposition; capped sentinel when
    /// one component exceeds [`EXACT_ENUMERATION_LIMIT`] formal configurations.
    fn count_domains(
        dim_ids: &[&str],
        domains: &[Vec<String>],
        rules: &ActiveRules<'_>,
    ) -> (usize, bool) {
        fn count_rec<'a>(
            idx: usize,
            comp: &[usize],
            dim_ids: &[&'a str],
            domains: &'a [Vec<String>],
            rules: &ActiveRules<'_>,
            current: &mut Vec<(&'a str, &'a str)>,
        ) -> usize {
            if idx == comp.len() {
                return 1;
            }
            let dim = comp[idx];
            let mut total = 0usize;
            for opt in &domains[dim] {
                let cand = (dim_ids[dim], opt.as_str());
                if !rules.conflicts(current, cand) {
                    current.push(cand);
                    total += count_rec(idx + 1, comp, dim_ids, domains, rules, current);
                    current.pop();
                }
            }
            total
        }

        let n = domains.len();
        if n == 0 {
            return (1, false);
        }
        let mut positions: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, &id) in dim_ids.iter().enumerate() {
            positions.entry(id).or_default().push(i);
        }
        let mut adj: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
        let link = |a: &str, b: &str, adj: &mut Vec<BTreeSet<usize>>| {
            if let (Some(pa), Some(pb)) = (positions.get(a), positions.get(b)) {
                for &i in pa {
                    for &j in pb {
                        if i != j {
                            adj[i].insert(j);
                            adj[j].insert(i);
                        }
                    }
                }
            }
        };
        for ((da, _), (db, _)) in &rules.pairs {
            link(da, db, &mut adj);
        }
        for ng in &rules.nary {
            let dims: Vec<&str> = ng.iter().map(|lit| lit.0).collect();
            for i in 0..dims.len() {
                for j in (i + 1)..dims.len() {
                    link(dims[i], dims[j], &mut adj);
                }
            }
        }

        let mut seen = vec![false; n];
        let mut total = 1usize;
        let mut capped = false;
        let mut zero = false;
        for start in 0..n {
            if seen[start] {
                continue;
            }
            let mut comp = Vec::new();
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(v) = stack.pop() {
                comp.push(v);
                for &w in &adj[v] {
                    if !seen[w] {
                        seen[w] = true;
                        stack.push(w);
                    }
                }
            }
            if zero {
                continue;
            }
            if comp.iter().any(|&d| domains[d].is_empty()) {
                zero = true;
                continue;
            }
            let product = comp
                .iter()
                .fold(1usize, |acc, &d| acc.saturating_mul(domains[d].len()));
            if product > EXACT_ENUMERATION_LIMIT {
                capped = true;
                continue;
            }
            let mut current = Vec::with_capacity(comp.len());
            let comp_count = count_rec(0, &comp, dim_ids, domains, rules, &mut current);
            if comp_count == 0 {
                zero = true;
            } else {
                total = total.saturating_mul(comp_count);
            }
        }
        if zero {
            (0, false)
        } else if capped {
            (usize::MAX, true)
        } else {
            (total, false)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn field(n: usize, opts: &[&str]) -> MorphologicalField {
        MorphologicalField {
            dimensions: (0..n)
                .map(|i| MorphologicalDimension {
                    id: format!("d{i}"),
                    label: format!("Dimension {i}"),
                    options: opts.iter().map(|s| s.to_string()).collect(),
                })
                .collect(),
            incompatibilities: vec![],
        }
    }

    #[test]
    fn large_unconstrained_field_counts_without_enumeration() {
        // 25x3: naive enumeration is 3^25 leaves; component counting is exact
        // and immediate because every dimension is its own component.
        let f = field(25, &["a", "b", "c"]);
        let r = f.propagate(&BTreeMap::new(), false);
        assert_eq!(r.total_formal_configurations, 3usize.pow(25));
        assert_eq!(r.surviving_count, 3usize.pow(25));
        assert!(!r.count_capped);
        assert_eq!(r.brave_viable_options["d0"].len(), 3);
        assert!(r.cautious_forced_options["d0"].is_empty());
        let c = f.count_configurations(false, &[]);
        assert_eq!(c.surviving_count, 3usize.pow(25));
        assert!(!c.count_capped);
    }

    #[test]
    fn large_fully_locked_field_is_trivial() {
        let f = field(40, &["a", "b"]);
        let locked: BTreeMap<String, String> =
            (0..40).map(|i| (format!("d{i}"), "a".to_string())).collect();
        let r = f.propagate(&locked, false);
        assert_eq!(r.surviving_count, 1);
        assert_eq!(r.cautious_forced_options["d39"], vec!["a".to_string()]);
        assert_eq!(r.brave_viable_options["d7"], vec!["a".to_string()]);
    }

    #[test]
    fn oversized_connected_component_is_capped_not_enumerated() {
        // One n-ary nogood coupling all 20 dimensions into a single component
        // whose formal product (3^20) exceeds the enumeration limit.
        let mut f = field(20, &["x", "y", "z"]);
        let nogood = vec![NaryIncompatibility {
            options: (0..20)
                .map(|i| ChoiceRef {
                    dimension: format!("d{i}"),
                    option: "x".into(),
                })
                .collect(),
            layer: ConsistencyLayer::Empirical,
            reason: String::new(),
        }];
        f.incompatibilities.clear();
        let r = f.propagate_with(&BTreeMap::new(), false, &nogood);
        assert!(r.count_capped);
        assert_eq!(r.surviving_count, usize::MAX);
        // Brave sets stay exact via per-option SAT search.
        assert_eq!(r.brave_viable_options["d0"].len(), 3);
        assert!(r.cautious_forced_options["d0"].is_empty());
    }

    #[test]
    fn small_field_counts_match_legacy_enumeration_including_normative() {
        let mut f = field(2, &["a", "b"]);
        f.dimensions[0].id = "d0".into();
        f.dimensions[1].id = "d1".into();
        f.incompatibilities = vec![CrossConsistencyRule {
            dim_a: "d0".into(),
            opt_a: "a".into(),
            dim_b: "d1".into(),
            opt_b: "a".into(),
            layer: ConsistencyLayer::Normative,
            reason: "preference only".into(),
        }];
        let feas = f.propagate(&BTreeMap::new(), false);
        assert_eq!(feas.surviving_count, 4);
        assert!(!feas.count_capped);
        let with_norm = f.propagate(&BTreeMap::new(), true);
        assert_eq!(with_norm.surviving_count, 3);
        assert_eq!(f.count_configurations(true, &[]).surviving_count, 3);
    }
}
