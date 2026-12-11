//! Kernel 3: Simonian Design Structure Matrix (DSM) analyzer.
//!
//! Grounded in Simon (1962) near-decomposability, Parnas (1972) information hiding and
//! Steward (1981) DSM partitioning & tearing:
//!
//! - **Partitioning**: Tarjan strongly connected components expose hidden *cyclic* coupling
//!   (modules that cannot be sequenced without iteration) and a topological sequencing of the
//!   acyclic condensation (providers before consumers).
//! - **Tearing**: for every cyclic cluster, the minimum-weight set of feedback dependencies to
//!   "tear" (assume, then verify) so that the cluster becomes sequenceable — exact via subset DP
//!   for clusters of up to [`EXACT_TEAR_LIMIT`] modules, Eades-Lin-Smyth greedy beyond.
//! - **Seam summary**: cyclic vs. acyclic coupling weight, per-module fan-in/out and a
//!   near-decomposability index (share of coupling weight trapped inside cycles).
//!
//! Edge convention: `from -> to` means `to` consumes / depends on information from `from`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::models::ProspectGraph;

pub const EXACT_TEAR_LIMIT: usize = 14;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DsmEdge {
    pub from: String,
    pub to: String,
    pub weight: f64,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Dsm {
    pub nodes: Vec<String>,
    pub edges: Vec<DsmEdge>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DsmCluster {
    /// Members in recommended execution order (tear-optimal for cyclic clusters).
    pub members: Vec<String>,
    pub cyclic: bool,
    pub internal_weight: f64,
    pub inbound_weight: f64,
    pub outbound_weight: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TearSet {
    pub cluster_members: Vec<String>,
    pub torn_edges: Vec<DsmEdge>,
    pub torn_weight: f64,
    pub exact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleCoupling {
    pub id: String,
    pub fan_in: usize,
    pub fan_out: usize,
    pub weight_in: f64,
    pub weight_out: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CouplingSummary {
    pub total_weight: f64,
    pub cyclic_weight: f64,
    pub acyclic_seam_weight: f64,
    /// `cyclic_weight / total_weight` (0 = perfectly sequenceable / nearly decomposable).
    pub cyclic_fraction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DsmAnalysis {
    /// All SCCs in sequencing (topological) order.
    pub clusters: Vec<DsmCluster>,
    /// Recommended overall sequence of modules.
    pub sequence: Vec<String>,
    /// Dependencies that point backwards in `sequence` (above-diagonal marks).
    pub feedback_marks: Vec<DsmEdge>,
    pub tear_sets: Vec<TearSet>,
    pub coupling: CouplingSummary,
    pub modules: Vec<ModuleCoupling>,
    /// Edges referencing unknown nodes (ignored in the analysis).
    pub dangling_edges: Vec<DsmEdge>,
}

impl DsmAnalysis {
    pub fn cyclic_clusters(&self) -> impl Iterator<Item = &DsmCluster> {
        self.clusters.iter().filter(|c| c.cyclic)
    }
}

/// Clamp a coupling weight to a finite, non-negative value: non-finite or
/// negative weights (e.g. `"inf"`, `"1e309"`, NaN from untrusted JSON) fall
/// back to the default coupling of 1.0, and -0.0 normalizes to 0.0. The tear
/// DP is only sound on finite weights.
/// 
fn sanitize_weight(w: f64) -> f64 {
    if w.is_finite() && w > 0.0 {
        w
    } else if w == 0.0 {
        0.0
    } else {
        1.0
    }
}

fn clean_edge(e: &DsmEdge) -> DsmEdge {
    DsmEdge {
        from: e.from.clone(),
        to: e.to.clone(),
        weight: sanitize_weight(e.weight),
        label: e.label.clone(),
    }
}

fn pos_zero(x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { x }
}

/// Map a seam's free-text coupling strength to a numeric weight.
pub fn coupling_weight(strength: &str) -> f64 {
    match strength.trim().to_ascii_lowercase().as_str() {
        "weak" | "low" | "" => 1.0,
        "moderate" | "medium" => 2.0,
        "strong" | "high" => 3.0,
        "critical" | "tight" => 4.0,
        other => other
            .parse::<f64>()
            .ok()
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0),
    }
}

impl Dsm {
    /// Modules become nodes, seams become weighted `source -> target` dependencies.
    pub fn from_graph(graph: &ProspectGraph) -> Self {
        let mut seen_nodes = BTreeSet::new();
        Self {
            nodes: graph
                .modules
                .iter()
                .map(|m| m.id.clone())
                .filter(|id| seen_nodes.insert(id.clone()))
                .collect(),
            edges: graph
                .seams
                .iter()
                .map(|s| DsmEdge {
                    from: s.source_module_id.clone(),
                    to: s.target_module_id.clone(),
                    weight: coupling_weight(&s.coupling_strength),
                    label: s.id.clone(),
                })
                .collect(),
        }
    }

    pub fn analyze(&self) -> DsmAnalysis {
        let index: BTreeMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect();
        let n = self.nodes.len();
        let weights: Vec<f64> = self.edges.iter().map(|e| sanitize_weight(e.weight)).collect();
        let clean_edges: Vec<DsmEdge> = self.edges.iter().map(clean_edge).collect();
        let mut dangling = Vec::new();
        let mut edges: Vec<(usize, usize, usize)> = Vec::new(); // (from, to, edge idx)
        for (k, e) in self.edges.iter().enumerate() {
            match (index.get(e.from.as_str()), index.get(e.to.as_str())) {
                (Some(&a), Some(&b)) => edges.push((a, b, k)),
                _ => dangling.push(clean_edge(e)),
            }
        }
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &(a, b, _) in &edges {
            if !adj[a].contains(&b) {
                adj[a].push(b);
            }
        }

        // Tarjan emits SCCs in reverse topological order; reverse for sequencing.
        let mut sccs = tarjan_scc(&adj);
        sccs.reverse();
        let mut comp_of = vec![0usize; n];
        for (ci, comp) in sccs.iter().enumerate() {
            for &v in comp {
                comp_of[v] = ci;
            }
        }

        let mut clusters = Vec::new();
        let mut tear_sets = Vec::new();
        let mut sequence_idx: Vec<usize> = Vec::new();
        for comp in &sccs {
            let self_loop = comp.len() == 1 && edges.iter().any(|&(a, b, _)| a == comp[0] && b == comp[0]);
            let cyclic = comp.len() > 1 || self_loop;
            let members: BTreeSet<usize> = comp.iter().copied().collect();
            let internal: Vec<(usize, usize, usize)> = edges
                .iter()
                .copied()
                .filter(|(a, b, _)| members.contains(a) && members.contains(b))
                .collect();
            let order = if comp.len() > 1 {
                let (order, exact) = tear_order(comp, &internal, &clean_edges);
                let pos: BTreeMap<usize, usize> = order.iter().enumerate().map(|(i, &v)| (v, i)).collect();
                let torn: Vec<DsmEdge> = internal
                    .iter()
                    .filter(|(a, b, _)| pos[a] >= pos[b])
                    .map(|&(_, _, k)| clean_edges[k].clone())
                    .collect();
                tear_sets.push(TearSet {
                    cluster_members: order.iter().map(|&v| self.nodes[v].clone()).collect(),
                    torn_weight: pos_zero(torn.iter().map(|e| e.weight).sum()),
                    torn_edges: torn,
                    exact,
                });
                order
            } else {
                if self_loop {
                    let torn: Vec<DsmEdge> = internal.iter().map(|&(_, _, k)| clean_edges[k].clone()).collect();
                    tear_sets.push(TearSet {
                        cluster_members: vec![self.nodes[comp[0]].clone()],
                        torn_weight: pos_zero(torn.iter().map(|e| e.weight).sum()),
                        torn_edges: torn,
                        exact: true,
                    });
                }
                comp.clone()
            };
            let w = |pred: &dyn Fn(usize, usize) -> bool| -> f64 {
                edges
                    .iter()
                    .filter(|(a, b, _)| pred(*a, *b))
                    .map(|&(_, _, k)| weights[k])
                    .sum()
            };
            clusters.push(DsmCluster {
                members: order.iter().map(|&v| self.nodes[v].clone()).collect(),
                cyclic,
                internal_weight: pos_zero(w(&|a, b| members.contains(&a) && members.contains(&b))),
                inbound_weight: pos_zero(w(&|a, b| !members.contains(&a) && members.contains(&b))),
                outbound_weight: pos_zero(w(&|a, b| members.contains(&a) && !members.contains(&b))),
            });
            sequence_idx.extend(order);
        }

        let pos: BTreeMap<usize, usize> = sequence_idx.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        let feedback_marks = edges
            .iter()
            .filter(|(a, b, _)| pos[a] >= pos[b])
            .map(|&(_, _, k)| clean_edges[k].clone())
            .collect();

        let total_weight: f64 = pos_zero(edges.iter().map(|&(_, _, k)| weights[k]).sum());
        let cyclic_weight: f64 = pos_zero(
            edges
            .iter()
            .filter(|(a, b, _)| comp_of[*a] == comp_of[*b] && clusters[comp_of[*a]].cyclic)
            .map(|&(_, _, k)| weights[k])
            .sum(),
        );

        let modules = (0..n)
            .map(|v| {
                let ins: Vec<&(usize, usize, usize)> = edges.iter().filter(|e| e.1 == v).collect();
                let outs: Vec<&(usize, usize, usize)> = edges.iter().filter(|e| e.0 == v).collect();
                ModuleCoupling {
                    id: self.nodes[v].clone(),
                    fan_in: ins.iter().map(|e| e.0).collect::<BTreeSet<_>>().len(),
                    fan_out: outs.iter().map(|e| e.1).collect::<BTreeSet<_>>().len(),
                    weight_in: pos_zero(ins.iter().map(|e| weights[e.2]).sum()),
                    weight_out: pos_zero(outs.iter().map(|e| weights[e.2]).sum()),
                }
            })
            .collect();

        DsmAnalysis {
            clusters,
            sequence: sequence_idx.iter().map(|&v| self.nodes[v].clone()).collect(),
            feedback_marks,
            tear_sets,
            coupling: CouplingSummary {
                total_weight,
                cyclic_weight,
                acyclic_seam_weight: pos_zero(total_weight - cyclic_weight),
                cyclic_fraction: pos_zero(if total_weight > 0.0 {
                    cyclic_weight / total_weight
                } else {
                    0.0
                }),
            },
            modules,
            dangling_edges: dangling,
        }
    }
}

/// Tarjan's SCC algorithm (iterative, so deep chains cannot overflow the stack).
pub fn tarjan_scc(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = adj.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut out = Vec::new();
    let mut counter = 0;

    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut call: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = counter;
        low[root] = counter;
        counter += 1;
        stack.push(root);
        on_stack[root] = true;

        while let Some(&mut (v, ref mut next)) = call.last_mut() {
            if *next < adj[v].len() {
                let w = adj[v][*next];
                *next += 1;
                if index[w] == usize::MAX {
                    index[w] = counter;
                    low[w] = counter;
                    counter += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    call.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                call.pop();
                if let Some(&(parent, _)) = call.last() {
                    low[parent] = low[parent].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut comp = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    comp.sort_unstable();
                    out.push(comp);
                }
            }
        }
    }
    out
}

/// Order a cyclic cluster to minimize total weight of backward (torn) dependencies.
/// Returns (order, exact).
fn tear_order(comp: &[usize], internal: &[(usize, usize, usize)], all: &[DsmEdge]) -> (Vec<usize>, bool) {
    let k = comp.len();
    let local: BTreeMap<usize, usize> = comp.iter().enumerate().map(|(i, &v)| (v, i)).collect();
    // w[a][b] = weight of dependencies a -> b
    let mut w = vec![vec![0.0f64; k]; k];
    for &(a, b, e) in internal {
        if a != b {
            w[local[&a]][local[&b]] += sanitize_weight(all[e].weight);
        }
    }

    if k <= EXACT_TEAR_LIMIT {
        // dp[mask] = min backward weight when `mask` occupies the first |mask| positions.
        let full = (1usize << k) - 1;
        let mut dp = vec![f64::INFINITY; 1 << k];
        let mut choice = vec![usize::MAX; 1 << k];
        dp[0] = 0.0;
        for mask in 0..=full {
            if !dp[mask].is_finite() {
                continue;
            }
            for (v, wv) in w.iter().enumerate() {
                if mask & (1 << v) != 0 {
                    continue;
                }
                // Placing v after `mask`: edges v -> u for u in mask point backwards.
                let back: f64 = (0..k).filter(|u| mask & (1 << u) != 0).map(|u| wv[u]).sum();
                let nm = mask | (1 << v);
                if dp[mask] + back < dp[nm] - 1e-12 {
                    dp[nm] = dp[mask] + back;
                    choice[nm] = v;
                }
            }
        }
        let mut order = Vec::with_capacity(k);
        let mut mask = full;
        while mask != 0 {
            let v = choice[mask];
            if v == usize::MAX {
                break;
            }
            order.push(comp[v]);
            mask &= !(1 << v);
        }
        // Defensive: never index out of bounds or drop modules, even if the
        // DP left a mask unreachable (cannot happen on finite weights).
        for &node in comp {
            if !order.contains(&node) {
                order.push(node);
            }
        }
        order.reverse();
        return (order, true);
    }

    // Eades-Lin-Smyth greedy feedback-arc-set heuristic.
    let mut remaining: BTreeSet<usize> = (0..k).collect();
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let wsum = |v: usize, rem: &BTreeSet<usize>, out: bool| -> f64 {
        rem.iter()
            .filter(|&&u| u != v)
            .map(|&u| if out { w[v][u] } else { w[u][v] })
            .sum()
    };
    while !remaining.is_empty() {
        loop {
            let sink = remaining.iter().copied().find(|&v| wsum(v, &remaining, true) == 0.0);
            match sink {
                Some(v) => {
                    remaining.remove(&v);
                    tail.push(v);
                }
                None => break,
            }
        }
        loop {
            let source = remaining.iter().copied().find(|&v| wsum(v, &remaining, false) == 0.0);
            match source {
                Some(v) => {
                    remaining.remove(&v);
                    head.push(v);
                }
                None => break,
            }
        }
        if let Some(v) = remaining
            .iter()
            .copied()
            .max_by(|&a, &b| {
                (wsum(a, &remaining, true) - wsum(a, &remaining, false))
                    .total_cmp(&(wsum(b, &remaining, true) - wsum(b, &remaining, false)))
            })
        {
            remaining.remove(&v);
            head.push(v);
        }
    }
    tail.reverse();
    head.extend(tail);
    (head.into_iter().map(|i| comp[i]).collect(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(a: &str, b: &str, w: f64) -> DsmEdge {
        DsmEdge {
            from: a.into(),
            to: b.into(),
            weight: w,
            label: format!("{a}->{b}"),
        }
    }

    fn dsm(nodes: &[&str], edges: Vec<DsmEdge>) -> Dsm {
        Dsm {
            nodes: nodes.iter().map(|s| s.to_string()).collect(),
            edges,
        }
    }

    #[test]
    fn acyclic_dsm_sequences_topologically() {
        let d = dsm(&["c", "a", "b"], vec![edge("a", "b", 1.0), edge("b", "c", 2.0)]);
        let r = d.analyze();
        assert_eq!(r.sequence, vec!["a", "b", "c"]);
        assert!(r.feedback_marks.is_empty());
        assert_eq!(r.cyclic_clusters().count(), 0);
        assert_eq!(r.coupling.cyclic_fraction, 0.0);
    }

    #[test]
    fn detects_hidden_cycle_and_tears_cheapest_edge() {
        let d = dsm(
            &["power", "rf", "fw", "enclosure"],
            vec![
                edge("power", "rf", 3.0),
                edge("rf", "fw", 2.0),
                edge("fw", "power", 1.0),
                edge("fw", "enclosure", 1.0),
                edge("ghost", "power", 1.0),
            ],
        );
        let r = d.analyze();
        let cyc: Vec<&DsmCluster> = r.cyclic_clusters().collect();
        assert_eq!(cyc.len(), 1);
        assert_eq!(cyc[0].members, vec!["power", "rf", "fw"]);
        assert_eq!(r.tear_sets.len(), 1);
        assert!(r.tear_sets[0].exact);
        assert_eq!(r.tear_sets[0].torn_weight, 1.0);
        assert_eq!(r.tear_sets[0].torn_edges[0].from, "fw");
        assert_eq!(r.sequence.last().map(String::as_str), Some("enclosure"));
        assert_eq!(r.feedback_marks.len(), 1);
        assert!((r.coupling.cyclic_weight - 6.0).abs() < 1e-12);
        assert!((r.coupling.cyclic_fraction - 6.0 / 7.0).abs() < 1e-12);
        assert_eq!(r.dangling_edges.len(), 1);
        let fw = r.modules.iter().find(|m| m.id == "fw").unwrap();
        assert_eq!((fw.fan_in, fw.fan_out), (1, 2));
    }

    #[test]
    fn greedy_tearing_handles_large_clusters() {
        let names: Vec<String> = (0..20).map(|i| format!("m{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut edges: Vec<DsmEdge> = (0..20).map(|i| edge(refs[i], refs[(i + 1) % 20], 5.0)).collect();
        edges.push(edge("m19", "m0", 0.0));
        edges[19].weight = 0.5; // m19 -> m0 is the weak link of the ring
        let r = dsm(&refs, edges).analyze();
        assert_eq!(r.tear_sets.len(), 1);
        assert!(!r.tear_sets[0].exact);
        assert!(r.tear_sets[0].torn_weight <= 0.5 + 1e-12, "{:?}", r.tear_sets[0]);
        // Iterative Tarjan copes with long chains.
        let chain: Vec<Vec<usize>> = (0..50_000).map(|i| if i + 1 < 50_000 { vec![i + 1] } else { vec![] }).collect();
        assert_eq!(tarjan_scc(&chain).len(), 50_000);
    }

    #[test]
    fn coupling_strength_parsing() {
        assert_eq!(coupling_weight("weak"), 1.0);
        assert_eq!(coupling_weight("Moderate"), 2.0);
        assert_eq!(coupling_weight("2.5"), 2.5);
        assert_eq!(coupling_weight("bogus"), 1.0);
    }
    #[test]
    fn coupling_weight_rejects_non_finite_and_non_positive() {
        assert_eq!(coupling_weight("inf"), 1.0);
        assert_eq!(coupling_weight("1e309"), 1.0);
        assert_eq!(coupling_weight("NaN"), 1.0);
        assert_eq!(coupling_weight("-2"), 1.0);
        assert_eq!(coupling_weight("2.5"), 2.5);
        assert_eq!(coupling_weight("strong"), 3.0);
    }

    #[test]
    fn non_finite_edge_weights_never_panic_the_tear_dp() {
        let g = dsm(
            &["a", "b"],
            vec![
                edge("a", "b", f64::INFINITY),
                edge("b", "a", f64::NAN),
                edge("a", "b", -0.0),
            ],
        );
        let a = g.analyze();
        assert_eq!(a.cyclic_clusters().count(), 1);
        assert_eq!(a.tear_sets.len(), 1);
        assert!(a.tear_sets[0].torn_weight.is_finite());
        assert!(a.coupling.total_weight.is_finite());
        assert_eq!(a.sequence.len(), 2);
    }

    #[test]
    fn coupling_totals_are_positive_zero_on_empty_graphs() {
        let a = Dsm::default().analyze();
        assert_eq!(a.coupling.total_weight, 0.0);
        assert!(!a.coupling.total_weight.is_sign_negative());
        assert!(!a.coupling.cyclic_fraction.is_sign_negative());
        assert!(!a.coupling.acyclic_seam_weight.is_sign_negative());
    }

}
