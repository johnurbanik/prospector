//! General Morphological Analysis (Zwicky Box) & Ritchey Two-Stage Cross-Consistency Assessment.
//!
//! Grounded in:
//! - Tom Ritchey (2006) "General Morphological Analysis": Strictly separate Logical & Empirical
//!   cross-consistency (what is *possible*) from Normative preferences (what is *desirable*).
//! - Raudberget (2012) Set-Based Concurrent Engineering (SBCE).

use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};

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
    pub surviving_count: usize,
    /// Options appearing in AT LEAST ONE consistent configuration (brave consequences).
    pub brave_viable_options: BTreeMap<String, Vec<String>>,
    /// Options required across ALL surviving configurations (cautious consequences).
    pub cautious_forced_options: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MorphologicalField {
    pub dimensions: Vec<MorphologicalDimension>,
    #[serde(default)]
    pub incompatibilities: Vec<CrossConsistencyRule>,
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
        let mut blocked: BTreeSet<((&str, &str), (&str, &str))> = BTreeSet::new();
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

        let total_formal = self
            .dimensions
            .iter()
            .fold(1usize, |acc, d| acc.saturating_mul(d.options.len().max(1)));

        let domains: Vec<Vec<(&str, &str)>> = self
            .dimensions
            .iter()
            .map(|d| {
                if let Some(locked) = locked_drivers.get(&d.id) {
                    vec![(d.id.as_str(), locked.as_str())]
                } else {
                    d.options
                        .iter()
                        .map(|opt| (d.id.as_str(), opt.as_str()))
                        .collect()
                }
            })
            .collect();

        let mut brave: BTreeMap<&str, BTreeSet<&str>> = self
            .dimensions
            .iter()
            .map(|d| (d.id.as_str(), BTreeSet::new()))
            .collect();
        let mut cautious: Option<BTreeMap<&str, BTreeSet<&str>>> = None;
        let mut surviving = 0usize;
        let mut current: Vec<(&str, &str)> = Vec::with_capacity(self.dimensions.len());

        fn dfs<'a>(
            idx: usize,
            domains: &[Vec<(&'a str, &'a str)>],
            blocked: &BTreeSet<((&'a str, &'a str), (&'a str, &'a str))>,
            current: &mut Vec<(&'a str, &'a str)>,
            brave: &mut BTreeMap<&'a str, BTreeSet<&'a str>>,
            cautious: &mut Option<BTreeMap<&'a str, BTreeSet<&'a str>>>,
            surviving: &mut usize,
        ) {
            if idx == domains.len() {
                *surviving += 1;
                for &(dim, opt) in current.iter() {
                    if let Some(set) = brave.get_mut(dim) {
                        set.insert(opt);
                    }
                }
                match cautious {
                    None => {
                        let mut map = BTreeMap::new();
                        for &(dim, opt) in current.iter() {
                            let mut s = BTreeSet::new();
                            s.insert(opt);
                            map.insert(dim, s);
                        }
                        *cautious = Some(map);
                    }
                    Some(map) => {
                        for &(dim, opt) in current.iter() {
                            if let Some(set) = map.get_mut(dim) {
                                set.retain(|&existing| existing == opt);
                            }
                        }
                    }
                }
                return;
            }

            for &cand in &domains[idx] {
                let conflict = current
                    .iter()
                    .any(|&prev| blocked.contains(&(prev, cand)));
                if !conflict {
                    current.push(cand);
                    dfs(idx + 1, domains, blocked, current, brave, cautious, surviving);
                    current.pop();
                }
            }
        }

        dfs(
            0,
            &domains,
            &blocked,
            &mut current,
            &mut brave,
            &mut cautious,
            &mut surviving,
        );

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
            brave_viable_options,
            cautious_forced_options,
        }
    }
}
