//! Simple Temporal Networks with Uncertainty (STNU) Triangular Dynamic Controllability.
//!
//! Grounded in Morris, Muscettola & Vidal (IJCAI 2001): separates controllable `Requirement`
//! links from Nature/vendor-controlled `Contingent` links to catch squeezed schedules and
//! derive conditional execution WAIT rules.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    #[default]
    Requirement,
    Contingent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemporalLink {
    pub id: String,
    pub source_event: String,
    pub target_event: String,
    pub lower: f64,
    pub upper: f64,
    #[serde(default)]
    pub kind: LinkKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuCheckResult {
    pub dynamically_controllable: bool,
    pub tightened_ab_bounds: Option<(f64, f64)>,
    pub wait_rule: Option<String>,
    pub violation_reason: Option<String>,
}

/// Verify Morris et al. (2001, Section 3) triangular STNU reduction.
pub fn check_triangle_stnu(
    ac_contingent: &TemporalLink,
    ab_requirement: &TemporalLink,
    bc_requirement: &TemporalLink,
) -> StnuCheckResult {
    let (x, y) = (ac_contingent.lower, ac_contingent.upper);
    let (p, q) = (ab_requirement.lower, ab_requirement.upper);
    let (u, v) = (bc_requirement.lower, bc_requirement.upper);

    if p + u > x || q + v < y {
        return StnuCheckResult {
            dynamically_controllable: false,
            tightened_ab_bounds: None,
            wait_rule: None,
            violation_reason: Some(format!(
                "Contingent link '{}' [{x}, {y}] is squeezed by requirement window [{}, {}].",
                ac_contingent.id,
                p + u,
                q + v
            )),
        };
    }

    // Follow case (v < 0 => B strictly follows C)
    if v < 0.0 {
        return StnuCheckResult {
            dynamically_controllable: true,
            tightened_ab_bounds: Some((p.max(x - v), q.min(y - u))),
            wait_rule: None,
            violation_reason: None,
        };
    }

    // Precede case (u >= 0 => B executes before/at C without observing C)
    if u >= 0.0 {
        let new_low = p.max(y - v);
        let new_high = q.min(x - u);
        if new_low > new_high {
            return StnuCheckResult {
                dynamically_controllable: false,
                tightened_ab_bounds: None,
                wait_rule: None,
                violation_reason: Some(format!(
                    "Precede reduction [{}, {}] on '{}' is empty: cannot schedule '{}' blindly before contingent '{}'.",
                    y - v,
                    x - u,
                    ab_requirement.id,
                    ab_requirement.target_event,
                    ac_contingent.target_event
                )),
            };
        }
        return StnuCheckResult {
            dynamically_controllable: true,
            tightened_ab_bounds: Some((new_low, new_high)),
            wait_rule: None,
            violation_reason: None,
        };
    }

    // Unordered case (u < 0 <= v) => Morris conditional WAIT rule
    let wait_expiry = y - v;
    let effective_low = p.max(x.min(wait_expiry));
    if effective_low > q || wait_expiry > q {
        return StnuCheckResult {
            dynamically_controllable: false,
            tightened_ab_bounds: None,
            wait_rule: None,
            violation_reason: Some(format!(
                "Conditional wait expiry ({wait_expiry}) exceeds '{}' upper deadline ({q}).",
                ab_requirement.id
            )),
        };
    }

    StnuCheckResult {
        dynamically_controllable: true,
        tightened_ab_bounds: Some((effective_low, q)),
        wait_rule: Some(format!(
            "Hold '{}' until EITHER contingent '{}' completes OR {wait_expiry} time units elapse after '{}'.",
            ab_requirement.target_event, ac_contingent.target_event, ac_contingent.source_event
        )),
        violation_reason: None,
    }
}

// =====================================================================================
// Full multi-node STNU Dynamic Controllability (Morris 2006 / Morris & Muscettola 2005
// labelled-distance-graph propagation, as systematized by Cairo, Hunsberger & Posenato).
// =====================================================================================

use std::collections::BTreeMap;

const DC_EPS: f64 = 1e-9;

/// A Morris WAIT: `event` may not execute until `contingent` has occurred OR `wait` time units
/// have elapsed since `activation`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitRule {
    pub event: String,
    pub contingent: String,
    pub activation: String,
    pub wait: f64,
    pub description: String,
    /// Explicit link-regression derivation of this conditional wait threshold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derivation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuCycleStep {
    pub from: String,
    pub to: String,
    pub weight: f64,
    pub derivation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuConflictCertificate {
    pub cycle: Vec<String>,
    pub steps: Vec<StnuCycleStep>,
    /// Sum of step weights around the cycle (`< 0.0` proves causal uncontrollability on paper).
    pub total_weight: f64,
    pub summary: String,
}

/// A contingent duration that the requirement network forces into a strictly narrower window
/// than Nature is allowed to use (so the plan would fail for some legitimate outcomes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SqueezedContingency {
    pub link_id: String,
    pub declared: (f64, f64),
    pub allowed: (f64, f64),
    /// Full source label of the squeezed window as stated on the graph
    /// (filled by the workspace solver; empty from the bare STNU
    /// kernel, which knows only ids and bounds).
    #[serde(default)]
    pub source_text: String,
    /// Explicit duration unit stated for the window, when one is
    /// stated (e.g. `months` for a 5-8 grow-out).
    #[serde(default)]
    pub unit: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeadlineSlack {
    pub link_id: String,
    pub source_event: String,
    pub target_event: String,
    pub deadline: f64,
    pub min_duration: f64,
    pub max_duration: f64,
    /// `[worst_case_slack, best_case_slack]` (`[deadline - max_duration, deadline - min_duration]`).
    pub slack_interval: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuCandidate {
    pub id: String,
    pub links: Vec<TemporalLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StnuDcResult {
    pub dynamically_controllable: bool,
    /// Events on a negative cycle of the (AllMax) labelled distance graph, if any.
    pub negative_cycle: Option<Vec<String>>,
    /// Explicit link-by-link negative cycle derivation when not dynamically controllable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_certificate: Option<StnuConflictCertificate>,
    pub squeezed_contingencies: Vec<SqueezedContingency>,
    pub wait_rules: Vec<WaitRule>,
    /// Derived requirement bounds `(from, to, lower, upper)` on `to - from` between controllable
    /// events that tighten the user's original links.
    pub tightened_bounds: Vec<(String, String, f64, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deadline_slacks: Vec<DeadlineSlack>,
    pub propagation_rounds: usize,
    pub violation_reason: Option<String>,
}

struct Contingent {
    activation: usize,
    node: usize,
    lower: f64,
}

type ShortestPathsOut = (Vec<Vec<f64>>, Vec<Vec<Option<usize>>>, Option<Vec<usize>>);

/// Floyd–Warshall with predecessor tracking. Returns `(closure, next, first_negative_cycle)`.
fn shortest_paths_with_next(w: &[Vec<f64>]) -> ShortestPathsOut {
    let n = w.len();
    let mut d = w.to_vec();
    let mut next: Vec<Vec<Option<usize>>> = (0..n)
        .map(|i| (0..n).map(|j| if d[i][j].is_finite() { Some(j) } else { None }).collect())
        .collect();
    for (i, row) in d.iter_mut().enumerate() {
        row[i] = row[i].min(0.0);
    }
    for k in 0..n {
        for i in 0..n {
            if !d[i][k].is_finite() {
                continue;
            }
            for j in 0..n {
                let cand = d[i][k] + d[k][j];
                if cand < d[i][j] - DC_EPS {
                    d[i][j] = cand;
                    next[i][j] = next[i][k];
                }
            }
        }
    }
    let cycle = (0..n).find(|&i| d[i][i] < -DC_EPS).map(|start| {
        let mut path = vec![start];
        let mut cur = next[start][start];
        while let Some(c) = cur {
            if c == start || path.len() > n {
                break;
            }
            path.push(c);
            cur = next[c][start];
        }
        path.push(start);
        path
    });
    (d, next, cycle)
}

fn shortest_paths(w: &[Vec<f64>]) -> (Vec<Vec<f64>>, Option<Vec<usize>>) {
    let (d, _, cyc) = shortest_paths_with_next(w);
    (d, cyc)
}

fn fmt_stnu_num(x: f64) -> String {
    let r = (x * 1e4).round() / 1e4;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r}")
    }
}

fn walk_derivation(
    i: usize,
    j: usize,
    next: &[Vec<Option<usize>>],
    step_why: &[Vec<String>],
    n: usize,
) -> String {
    if i == j {
        return "0".into();
    }
    let mut parts = Vec::new();
    let mut cur = i;
    let mut guard = 0usize;
    while cur != j && guard <= n {
        let Some(nxt) = next[cur][j] else {
            break;
        };
        if !step_why[cur][nxt].is_empty() {
            parts.push(step_why[cur][nxt].clone());
        }
        if nxt == cur {
            break;
        }
        cur = nxt;
        guard += 1;
    }
    if parts.is_empty() {
        step_why[i][j].clone()
    } else {
        parts.join(" + ")
    }
}

fn build_stnu_conflict_cert(
    cyc: &[usize],
    mat: &[Vec<f64>],
    mat_why: &[Vec<String>],
    names: &[String],
) -> StnuConflictCertificate {
    let round6 = |x: f64| (x * 1e6).round() / 1e6;
    let cycle_names: Vec<String> = cyc.iter().map(|&i| names[i].clone()).collect();
    let mut steps = Vec::new();
    let mut total = 0.0f64;
    for win in cyc.windows(2) {
        let (u, v) = (win[0], win[1]);
        let w = mat[u][v];
        if w.is_finite() {
            total += w;
        }
        steps.push(StnuCycleStep {
            from: names[u].clone(),
            to: names[v].clone(),
            weight: round6(w),
            derivation: mat_why[u][v].clone(),
        });
    }
    let total_weight = round6(total);
    let summary = format!(
        "Negative cycle {} sums to {:.4} < 0 ({} regressed steps).",
        cycle_names.join(" -> "),
        total_weight,
        steps.len()
    );
    StnuConflictCertificate {
        cycle: cycle_names,
        steps,
        total_weight,
        summary,
    }
}

/// Check full Dynamic Controllability of an STNU given as requirement + contingent links.
///
/// Requirement links `[l, u]` constrain `target - source`; contingent links `(A, l, u, C)` say
/// Nature picks `C - A` in `[l, u]` (with `0 <= l <= u`) after the agent executes `A`.
pub fn check_dynamic_controllability(links: &[TemporalLink]) -> Result<StnuDcResult, String> {
    let mut idx: BTreeMap<&str, usize> = BTreeMap::new();
    let mut names: Vec<String> = Vec::new();
    for l in links {
        for e in [&l.source_event, &l.target_event] {
            if !idx.contains_key(e.as_str()) {
                idx.insert(e.as_str(), names.len());
                names.push(e.clone());
            }
        }
    }
    let n = names.len();
    let inf = f64::INFINITY;
    let mut d = vec![vec![inf; n]; n];
    let mut d_why = vec![vec![String::new(); n]; n];
    for (i, row) in d.iter_mut().enumerate() {
        row[i] = 0.0;
    }
    let mut ctg: Vec<Contingent> = Vec::new();
    let mut ctg_ids: Vec<&str> = Vec::new();
    for l in links {
        if !l.lower.is_finite() || !l.upper.is_finite() || l.lower > l.upper {
            return Err(format!("Link '{}' has invalid bounds [{}, {}].", l.id, l.lower, l.upper));
        }
        let (a, b) = (idx[l.source_event.as_str()], idx[l.target_event.as_str()]);
        if a == b {
            return Err(format!("Link '{}' connects '{}' to itself.", l.id, l.source_event));
        }
        if l.kind == LinkKind::Contingent {
            if l.lower < 0.0 || !l.upper.is_finite() {
                return Err(format!(
                    "Contingent link '{}' needs finite bounds with 0 <= lower <= upper.",
                    l.id
                ));
            }
            if ctg.iter().any(|c| c.node == b) {
                return Err(format!(
                    "Event '{}' is the target of more than one contingent link.",
                    l.target_event
                ));
            }
            ctg.push(Contingent { activation: a, node: b, lower: l.lower });
            ctg_ids.push(l.id.as_str());
        }
        if l.upper < d[a][b] {
            d[a][b] = l.upper;
            d_why[a][b] = format!("{}.upper({})", l.id, fmt_stnu_num(l.upper));
        }
        if -l.lower < d[b][a] {
            d[b][a] = -l.lower;
            d_why[b][a] = format!("-{}.lower({})", l.id, fmt_stnu_num(-l.lower));
        }
    }
    if ctg.iter().any(|c| ctg.iter().any(|o| o.activation == c.node && o.node == c.activation)) {
        return Err("Contingent links may not form a 2-cycle.".into());
    }

    let round6 = |x: f64| (x * 1e6).round() / 1e6;
    let mut deadline_slacks = Vec::new();
    for (skip_idx, dl) in links.iter().enumerate() {
        if dl.kind != LinkKind::Requirement || dl.lower > DC_EPS || !dl.upper.is_finite() {
            continue;
        }
        let mut d_other = vec![vec![inf; n]; n];
        for (i, row) in d_other.iter_mut().enumerate() {
            row[i] = 0.0;
        }
        for (k_idx, other) in links.iter().enumerate() {
            if k_idx == skip_idx {
                continue;
            }
            let (oa, ob) = (idx[other.source_event.as_str()], idx[other.target_event.as_str()]);
            d_other[oa][ob] = d_other[oa][ob].min(other.upper);
            d_other[ob][oa] = d_other[ob][oa].min(-other.lower);
        }
        let (closed_other, cyc_other) = shortest_paths(&d_other);
        if cyc_other.is_none() {
            let (da, db) = (idx[dl.source_event.as_str()], idx[dl.target_event.as_str()]);
            let max_dur = closed_other[da][db];
            let min_dur = -closed_other[db][da];
            if max_dur.is_finite() && min_dur.is_finite() && max_dur >= min_dur - DC_EPS {
                deadline_slacks.push(DeadlineSlack {
                    link_id: dl.id.clone(),
                    source_event: dl.source_event.clone(),
                    target_event: dl.target_event.clone(),
                    deadline: round6(dl.upper),
                    min_duration: round6(min_dur),
                    max_duration: round6(max_dur),
                    slack_interval: [round6(dl.upper - max_dur), round6(dl.upper - min_dur)],
                });
            }
        }
    }

    // Squeeze detection on the plain STN closure.
    let (closure, stn_next, stn_cycle) = shortest_paths_with_next(&d);
    if let Some(cyc) = stn_cycle {
        let cert = build_stnu_conflict_cert(&cyc, &d, &d_why, &names);
        return Ok(StnuDcResult {
            dynamically_controllable: false,
            negative_cycle: Some(cyc.iter().map(|&i| names[i].clone()).collect()),
            conflict_certificate: Some(cert),
            squeezed_contingencies: Vec::new(),
            wait_rules: Vec::new(),
            tightened_bounds: Vec::new(),
            deadline_slacks,
            propagation_rounds: 0,
            violation_reason: Some("Requirement network is inconsistent (negative cycle) even before contingencies.".into()),
        });
    }
    let prev_d_why = d_why.clone();
    for i in 0..n {
        for j in 0..n {
            if i != j && closure[i][j].is_finite() && (closure[i][j] < d[i][j] - DC_EPS || d_why[i][j].is_empty()) {
                d_why[i][j] = walk_derivation(i, j, &stn_next, &prev_d_why, n);
            }
        }
    }
    let mut squeezed = Vec::new();
    for (c, id) in ctg.iter().zip(&ctg_ids) {
        let link = links.iter().find(|l| l.id == *id).ok_or("internal: missing link")?;
        let allowed = (-closure[c.node][c.activation], closure[c.activation][c.node]);
        if allowed.0 > link.lower + DC_EPS || allowed.1 < link.upper - DC_EPS {
            squeezed.push(SqueezedContingency {
                link_id: link.id.clone(),
                declared: (link.lower, link.upper),
                allowed,
                source_text: String::new(),
                unit: String::new(),
            });
        }
    }

    // Labelled distance graph: ordinary `d`, upper-case edges `upper[x][c]` (x -> A_c labelled C),
    // lower-case edges A_c -> C labelled c with weight `lower_c` (fixed).
    let mut upper = vec![vec![inf; ctg.len()]; n];
    let mut upper_why = vec![vec![String::new(); ctg.len()]; n];
    for (ci, c) in ctg.iter().enumerate() {
        let link = links.iter().find(|l| l.id == ctg_ids[ci]).ok_or("internal: missing link")?;
        upper[c.node][ci] = -link.upper;
        upper_why[c.node][ci] = format!("-{}.upper({})", link.id, fmt_stnu_num(-link.upper));
    }
    let mut d = closure;
    let cutoff = (n * n).max(16);
    let mut rounds = 0;
    loop {
        rounds += 1;
        // AllMax projection: upper-case edges behave like ordinary ones.
        let mut allmax = d.clone();
        let mut allmax_why = d_why.clone();
        for (x, row) in upper.iter().enumerate() {
            for (ci, &w) in row.iter().enumerate() {
                let a = ctg[ci].activation;
                if w < allmax[x][a] {
                    allmax[x][a] = w;
                    allmax_why[x][a] = format!("WAIT[{}]({})", ctg_ids[ci], upper_why[x][ci]);
                }
            }
        }
        let (_, _, cyc) = shortest_paths_with_next(&allmax);
        if let Some(cyc) = cyc {
            let cert = build_stnu_conflict_cert(&cyc, &allmax, &allmax_why, &names);
            return Ok(StnuDcResult {
                dynamically_controllable: false,
                negative_cycle: Some(cyc.iter().map(|&i| names[i].clone()).collect()),
                conflict_certificate: Some(cert),
                squeezed_contingencies: squeezed,
                wait_rules: Vec::new(),
                tightened_bounds: Vec::new(),
                deadline_slacks,
                propagation_rounds: rounds,
                violation_reason: Some(
                    "Negative cycle in the AllMax projection: Nature can force a constraint violation.".into(),
                ),
            });
        }
        if rounds > cutoff {
            return Ok(StnuDcResult {
                dynamically_controllable: false,
                negative_cycle: None,
                conflict_certificate: None,
                squeezed_contingencies: squeezed,
                wait_rules: Vec::new(),
                tightened_bounds: Vec::new(),
                deadline_slacks,
                propagation_rounds: rounds,
                violation_reason: Some("Propagation did not reach quiescence within the cutoff bound.".into()),
            });
        }

        let mut changed = false;
        // No-case: ordinary closure.
        let (closed, next_closed, _) = shortest_paths_with_next(&d);
        let snap_why = d_why.clone();
        for i in 0..n {
            for j in 0..n {
                if closed[i][j] < d[i][j] - DC_EPS {
                    d[i][j] = closed[i][j];
                    d_why[i][j] = walk_derivation(i, j, &next_closed, &snap_why, n);
                    changed = true;
                }
            }
        }
        for (ci, c) in ctg.iter().enumerate() {
            // Upper-case: P --v--> Q --C:w--> A  =>  P --C:(v+w)--> A
            for q in 0..n {
                let w = upper[q][ci];
                if !w.is_finite() {
                    continue;
                }
                let uw_q = upper_why[q][ci].clone();
                for p in 0..n {
                    if p != q && d[p][q].is_finite() {
                        let val = d[p][q] + w;
                        if val < upper[p][ci] - DC_EPS {
                            upper[p][ci] = val;
                            upper_why[p][ci] = format!("{} + {}", d_why[p][q], uw_q);
                            changed = true;
                        }
                    }
                }
            }
            // Lower-case: A --c:x--> C --w--> R, w < 0  =>  A --(x+w)--> R
            for r in 0..n {
                if r != c.node && d[c.node][r] < 0.0 {
                    let val = c.lower + d[c.node][r];
                    if val < d[c.activation][r] - DC_EPS {
                        d[c.activation][r] = val;
                        d_why[c.activation][r] = format!(
                            "{}.lower({}) + ({})",
                            ctg_ids[ci],
                            fmt_stnu_num(c.lower),
                            d_why[c.node][r]
                        );
                        changed = true;
                    }
                }
            }
            // Cross-case: A --c:x--> C --D:w--> R_D, w < 0, D != C  =>  A --D:(x+w)--> R_D
            for (di, _) in ctg.iter().enumerate() {
                if di != ci && upper[c.node][di] < 0.0 {
                    let val = c.lower + upper[c.node][di];
                    if val < upper[c.activation][di] - DC_EPS {
                        upper[c.activation][di] = val;
                        upper_why[c.activation][di] = format!(
                            "{}.lower({}) + ({})",
                            ctg_ids[ci],
                            fmt_stnu_num(c.lower),
                            upper_why[c.node][di]
                        );
                        changed = true;
                    }
                }
            }
        }
        // Label removal: R --C:w--> A with w >= -x_C  =>  R --w--> A
        for (ci, c) in ctg.iter().enumerate() {
            for r in 0..n {
                let w = upper[r][ci];
                if w.is_finite() && w >= -c.lower - DC_EPS && w < d[r][c.activation] - DC_EPS {
                    d[r][c.activation] = w;
                    d_why[r][c.activation] = format!("label_remove({})", upper_why[r][ci]);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Wait rules: negative upper-case edges on *controllable* events, skipping waits that are
    // already implied unconditionally (ordinary edge as tight) or because the event always
    // follows the contingent anyway (C - R <= 0).
    let contingent_nodes: Vec<usize> = ctg.iter().map(|c| c.node).collect();
    let mut wait_rules = Vec::new();
    for (ci, c) in ctg.iter().enumerate() {
        for r in 0..n {
            let w = upper[r][ci];
            let redundant = d[r][c.activation] <= w + DC_EPS || d[r][c.node] <= DC_EPS;
            if contingent_nodes.contains(&r) || r == c.activation || w >= 0.0 || redundant {
                continue;
            }
            let (event, contingent, activation) =
                (names[r].clone(), names[c.node].clone(), names[c.activation].clone());
            let derivation = Some(upper_why[r][ci].clone()).filter(|s| !s.is_empty());
            wait_rules.push(WaitRule {
                description: format!(
                    "Hold '{event}' until EITHER contingent '{contingent}' completes OR {} time units elapse after '{activation}'.",
                    -w
                ),
                event,
                contingent,
                activation,
                wait: -w,
                derivation,
            });
        }
    }

    // Tightened requirement bounds between controllable events vs. the original links.
    let mut tightened = Vec::new();
    for l in links.iter().filter(|l| l.kind == LinkKind::Requirement) {
        let (a, b) = (idx[l.source_event.as_str()], idx[l.target_event.as_str()]);
        if contingent_nodes.contains(&a) || contingent_nodes.contains(&b) {
            continue;
        }
        let (lo, hi) = (-d[b][a], d[a][b]);
        if lo > l.lower + DC_EPS || hi < l.upper - DC_EPS {
            tightened.push((l.source_event.clone(), l.target_event.clone(), lo, hi));
        }
    }

    Ok(StnuDcResult {
        dynamically_controllable: true,
        negative_cycle: None,
        conflict_certificate: None,
        squeezed_contingencies: squeezed,
        wait_rules,
        tightened_bounds: tightened,
        deadline_slacks,
        propagation_rounds: rounds,
        violation_reason: None,
    })
}

/// Evaluate multiple candidate STNU schedules in one pass.
pub fn check_schedule_candidates(
    candidates: &[StnuCandidate],
) -> Result<BTreeMap<String, StnuDcResult>, String> {
    if candidates.is_empty() {
        return Err("Supply at least one schedule candidate.".into());
    }
    let mut out = BTreeMap::new();
    for cand in candidates {
        if cand.id.trim().is_empty() {
            return Err("Schedule candidate ID must be non-empty.".into());
        }
        out.insert(cand.id.clone(), check_dynamic_controllability(&cand.links)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: &str, a: &str, b: &str, lo: f64, hi: f64, kind: LinkKind) -> TemporalLink {
        TemporalLink {
            id: id.into(),
            source_event: a.into(),
            target_event: b.into(),
            lower: lo,
            upper: hi,
            kind,
        }
    }
    use LinkKind::{Contingent as C, Requirement as R};

    #[test]
    fn agrees_with_triangular_reduction_on_morris_examples() {
        let fab = link("pcb_fab", "order", "arrive", 10.0, 24.0, C);
        // squeezed
        let r = check_dynamic_controllability(&[
            fab.clone(),
            link("ab", "order", "bringup", 2.0, 5.0, R),
            link("bc", "bringup", "arrive", 0.0, 12.0, R),
        ])
        .unwrap();
        assert!(!r.dynamically_controllable);
        assert!(r.negative_cycle.is_some());
        assert_eq!(r.squeezed_contingencies.len(), 1);
        assert_eq!(r.squeezed_contingencies[0].allowed.1, 17.0);

        // unordered case -> wait 16
        let r = check_dynamic_controllability(&[
            fab.clone(),
            link("ab", "order", "jig", 5.0, 30.0, R),
            link("bc", "jig", "arrive", -6.0, 8.0, R),
        ])
        .unwrap();
        assert!(r.dynamically_controllable, "{r:?}");
        assert_eq!(r.wait_rules.len(), 1);
        assert_eq!(r.wait_rules[0].event, "jig");
        assert!((r.wait_rules[0].wait - 16.0).abs() < 1e-9);
        assert!(r.squeezed_contingencies.is_empty());
    }

    #[test]
    fn blind_precede_is_not_controllable() {
        // B must happen 1..2 before contingent C (A -> C in [1, 10]); B cannot observe C.
        let r = check_dynamic_controllability(&[
            link("ac", "a", "c", 1.0, 10.0, C),
            link("bc", "b", "c", 1.0, 2.0, R),
        ])
        .unwrap();
        assert!(!r.dynamically_controllable);
        assert!(r.squeezed_contingencies.is_empty());
        let cyc = r.negative_cycle.unwrap();
        assert!(cyc.contains(&"a".to_string()) && cyc.contains(&"b".to_string()));
    }

    #[test]
    fn multi_node_chain_with_two_contingencies() {
        // order -[10,24]-> boards (vendor), boards -> bringup [1,3], bringup -[2,6]-> cert (lab),
        // ship must be within 40 of order and after cert.
        let links = vec![
            link("fab", "order", "boards", 10.0, 24.0, C),
            link("b2u", "boards", "bringup", 1.0, 3.0, R),
            link("lab", "bringup", "cert", 2.0, 6.0, C),
            link("c2s", "cert", "ship", 0.0, 5.0, R),
            link("deadline", "order", "ship", 0.0, 40.0, R),
        ];
        let ok = check_dynamic_controllability(&links).unwrap();
        assert!(ok.dynamically_controllable, "{ok:?}");

        let mut tight = links.clone();
        tight[4] = link("deadline", "order", "ship", 0.0, 30.0, R);
        let bad = check_dynamic_controllability(&tight).unwrap();
        assert!(!bad.dynamically_controllable);
        assert!(bad.violation_reason.is_some());
    }

    #[test]
    fn cross_case_wait_through_chained_contingencies() {
        // X must start within 3 after both contingents could finish, but at most 2 before
        // second contingent ends: generates waits on the second activation.
        let links = vec![
            link("c1", "a", "b", 1.0, 4.0, C),
            link("c2", "b", "c", 1.0, 5.0, C),
            link("xc", "x", "c", -1.0, 2.0, R),
            link("ax", "a", "x", 0.0, 20.0, R),
        ];
        let r = check_dynamic_controllability(&links).unwrap();
        assert!(r.dynamically_controllable, "{r:?}");
        let w = r.wait_rules.iter().find(|w| w.event == "x" && w.contingent == "c").expect("wait on c");
        assert!((w.wait - 3.0).abs() < 1e-9 && w.activation == "b");
    }

    #[test]
    fn rejects_malformed_networks() {
        assert!(check_dynamic_controllability(&[link("x", "a", "b", 5.0, 1.0, R)]).is_err());
        assert!(check_dynamic_controllability(&[link("x", "a", "b", -1.0, 1.0, C)]).is_err());
        assert!(check_dynamic_controllability(&[
            link("x", "a", "c", 1.0, 2.0, C),
            link("y", "b", "c", 1.0, 2.0, C),
        ])
        .is_err());
        let r = check_dynamic_controllability(&[
            link("x", "a", "b", 5.0, 6.0, R),
            link("y", "b", "a", 0.0, 1.0, R),
        ])
        .unwrap();
        assert!(!r.dynamically_controllable);
        assert!(r.violation_reason.unwrap().contains("Requirement network"));
    }
    #[test]
    fn rejects_non_finite_link_bounds() {
        assert!(check_dynamic_controllability(&[link("x", "a", "b", 0.0, f64::INFINITY, R)]).is_err());
        assert!(check_dynamic_controllability(&[link("x", "a", "b", f64::NEG_INFINITY, 1.0, R)]).is_err());
        assert!(check_dynamic_controllability(&[link("x", "a", "b", f64::NAN, 1.0, C)]).is_err());
    }

}
