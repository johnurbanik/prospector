//! Kernel 2: Compact pure-Rust Two-Phase Simplex LP solver.
//!
//! Dense tableau simplex with Bland's anti-cycling rule, sized for human-scale problems
//! (tens of variables / constraints). Returns primal solutions and dual shadow prices
//! (`d objective / d rhs_i`). Built on top of it:
//!
//! - [`credal_envelope`]: Tier-3 credal `[P_min, P_max]` bounds of a query event / expectation
//!   over all probability distributions satisfying linear (imprecise) probability constraints.
//! - [`minimax_regret`]: Boutilier, Patrascu, Poupart & Schuurmans (2006) minimax-regret choice
//!   under a polytope of feasible utility weights `W`:
//!   `PMR(a, a') = max_{w in W} w.(f(a') - f(a))`, `MR(a) = max_{a'} PMR(a, a')`,
//!   recommend `argmin_a MR(a)`.

use serde::{Deserialize, Serialize};

const LP_EPS: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Le,
    Ge,
    Eq,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LpConstraint {
    pub coeffs: Vec<f64>,
    pub relation: Relation,
    pub rhs: f64,
}

impl LpConstraint {
    pub fn le(coeffs: Vec<f64>, rhs: f64) -> Self {
        Self {
            coeffs,
            relation: Relation::Le,
            rhs,
        }
    }

    pub fn ge(coeffs: Vec<f64>, rhs: f64) -> Self {
        Self {
            coeffs,
            relation: Relation::Ge,
            rhs,
        }
    }

    pub fn eq(coeffs: Vec<f64>, rhs: f64) -> Self {
        Self {
            coeffs,
            relation: Relation::Eq,
            rhs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sense {
    Minimize,
    Maximize,
}

/// `optimize objective . x  s.t.  constraints,  x >= 0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearProgram {
    pub sense: Sense,
    pub objective: Vec<f64>,
    pub constraints: Vec<LpConstraint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LpStatus {
    Optimal,
    Infeasible,
    Unbounded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LpSolution {
    pub status: LpStatus,
    pub x: Vec<f64>,
    pub objective: f64,
    /// Shadow price of each constraint: d(optimal objective) / d(rhs_i).
    pub duals: Vec<f64>,
    pub pivots: usize,
}

struct Tableau {
    rows: Vec<Vec<f64>>,
    basis: Vec<usize>,
    ncols: usize,
    pivots: usize,
}

impl Tableau {
    fn pivot(&mut self, reduced: &mut [f64], r: usize, c: usize) {
        let p = self.rows[r][c];
        for v in self.rows[r].iter_mut() {
            *v /= p;
        }
        let pivot_row = self.rows[r].clone();
        for (i, row) in self.rows.iter_mut().enumerate() {
            if i == r {
                continue;
            }
            let f = row[c];
            if f.abs() > 0.0 {
                for (v, pv) in row.iter_mut().zip(&pivot_row) {
                    *v -= f * pv;
                    if v.abs() < 1e-13 {
                        *v = 0.0;
                    }
                }
            }
        }
        let f = reduced[c];
        if f.abs() > 0.0 {
            for (v, pv) in reduced.iter_mut().zip(&pivot_row) {
                *v -= f * pv;
            }
        }
        self.basis[r] = c;
        self.pivots += 1;
    }

    /// Reduced-cost row for `cost` under the current basis; last entry = -objective.
    fn reduced_costs(&self, cost: &[f64]) -> Vec<f64> {
        let mut d: Vec<f64> = cost.to_vec();
        d.push(0.0);
        for (row, &b) in self.rows.iter().zip(&self.basis) {
            let cb = cost[b];
            if cb != 0.0 {
                for (dj, aij) in d.iter_mut().zip(row) {
                    *dj -= cb * aij;
                }
            }
        }
        d
    }

    /// Minimize `cost` from the current basic feasible solution. Returns false if unbounded.
    fn run(&mut self, cost: &[f64], allowed: &[bool], max_pivots: usize) -> Result<bool, String> {
        let mut d = self.reduced_costs(cost);
        let rhs = self.ncols;
        loop {
            if self.pivots > max_pivots {
                return Err("Simplex pivot limit exceeded.".into());
            }
            let Some(enter) = (0..self.ncols).find(|&j| allowed[j] && d[j] < -LP_EPS) else {
                return Ok(true);
            };
            let mut leave: Option<(usize, f64)> = None;
            for (i, row) in self.rows.iter().enumerate() {
                if row[enter] > LP_EPS {
                    let ratio = row[rhs] / row[enter];
                    let better = match leave {
                        None => true,
                        Some((li, lr)) => {
                            ratio < lr - LP_EPS
                                || ((ratio - lr).abs() <= LP_EPS && self.basis[i] < self.basis[li])
                        }
                    };
                    if better {
                        leave = Some((i, ratio));
                    }
                }
            }
            match leave {
                None => return Ok(false),
                Some((r, _)) => self.pivot(&mut d, r, enter),
            }
        }
    }
}

impl LinearProgram {
    pub fn new(sense: Sense, objective: Vec<f64>) -> Self {
        Self {
            sense,
            objective,
            constraints: Vec::new(),
        }
    }

    pub fn with(mut self, c: LpConstraint) -> Self {
        self.constraints.push(c);
        self
    }

    pub fn solve(&self) -> Result<LpSolution, String> {
        let n = self.objective.len();
        let m = self.constraints.len();
        if self.objective.iter().any(|v| !v.is_finite()) {
            return Err("Objective coefficients must be finite.".into());
        }
        for (i, c) in self.constraints.iter().enumerate() {
            if c.coeffs.len() != n {
                return Err(format!(
                    "Constraint {i} has {} coefficients, expected {n}.",
                    c.coeffs.len()
                ));
            }
            if !c.rhs.is_finite() || c.coeffs.iter().any(|v| !v.is_finite()) {
                return Err(format!("Constraint {i} has non-finite entries."));
            }
        }

        // Normalize to non-negative rhs.
        let mut sign = vec![1.0f64; m];
        let mut rels = Vec::with_capacity(m);
        for (i, c) in self.constraints.iter().enumerate() {
            let mut rel = c.relation;
            if c.rhs < 0.0 {
                sign[i] = -1.0;
                rel = match rel {
                    Relation::Le => Relation::Ge,
                    Relation::Ge => Relation::Le,
                    Relation::Eq => Relation::Eq,
                };
            }
            rels.push(rel);
        }

        // Column layout: originals | one slack/surplus per inequality | artificials.
        let mut ncols = n;
        let mut slack_col = vec![None; m];
        for (i, rel) in rels.iter().enumerate() {
            if *rel != Relation::Eq {
                slack_col[i] = Some(ncols);
                ncols += 1;
            }
        }
        let mut art_col = vec![None; m];
        for (i, rel) in rels.iter().enumerate() {
            if *rel != Relation::Le {
                art_col[i] = Some(ncols);
                ncols += 1;
            }
        }

        let mut rows = vec![vec![0.0f64; ncols + 1]; m];
        let mut basis = vec![0usize; m];
        let mut is_art = vec![false; ncols];
        for (i, c) in self.constraints.iter().enumerate() {
            for (j, &a) in c.coeffs.iter().enumerate() {
                rows[i][j] = sign[i] * a;
            }
            rows[i][ncols] = sign[i] * c.rhs;
            match rels[i] {
                Relation::Le => {
                    let s = slack_col[i].unwrap_or(0);
                    rows[i][s] = 1.0;
                    basis[i] = s;
                }
                Relation::Ge | Relation::Eq => {
                    if let Some(s) = slack_col[i] {
                        rows[i][s] = -1.0;
                    }
                    let a = art_col[i].unwrap_or(0);
                    rows[i][a] = 1.0;
                    is_art[a] = true;
                    basis[i] = a;
                }
            }
        }
        let mut tab = Tableau {
            rows,
            basis,
            ncols,
            pivots: 0,
        };
        let max_pivots = 10_000 + 50 * (m + ncols);

        // Phase 1: minimize sum of artificials.
        if is_art.iter().any(|&a| a) {
            let cost1: Vec<f64> = is_art.iter().map(|&a| if a { 1.0 } else { 0.0 }).collect();
            let all = vec![true; ncols];
            tab.run(&cost1, &all, max_pivots)?;
            let infeas: f64 = tab
                .basis
                .iter()
                .zip(&tab.rows)
                .filter(|(b, _)| is_art[**b])
                .map(|(_, r)| r[ncols])
                .sum();
            if infeas > 1e-7 {
                return Ok(LpSolution {
                    status: LpStatus::Infeasible,
                    x: vec![0.0; n],
                    objective: f64::NAN,
                    duals: vec![0.0; m],
                    pivots: tab.pivots,
                });
            }
            // Drive zero-level artificials out of the basis where possible.
            for r in 0..m {
                if is_art[tab.basis[r]]
                    && let Some(c) = (0..ncols).find(|&j| !is_art[j] && tab.rows[r][j].abs() > LP_EPS)
                {
                    let mut dummy = vec![0.0; ncols + 1];
                    tab.pivot(&mut dummy, r, c);
                }
            }
        }

        // Phase 2.
        let flip = if self.sense == Sense::Maximize { -1.0 } else { 1.0 };
        let mut cost2 = vec![0.0f64; ncols];
        for (j, &c) in self.objective.iter().enumerate() {
            cost2[j] = flip * c;
        }
        let allowed: Vec<bool> = is_art.iter().map(|&a| !a).collect();
        let bounded = tab.run(&cost2, &allowed, max_pivots)?;

        let mut x = vec![0.0f64; n];
        for (row, &b) in tab.rows.iter().zip(&tab.basis) {
            if b < n {
                x[b] = row[ncols].max(0.0);
            }
        }
        let objective: f64 = self.objective.iter().zip(&x).map(|(c, v)| c * v).sum();
        if !bounded {
            return Ok(LpSolution {
                status: LpStatus::Unbounded,
                x,
                objective: if self.sense == Sense::Maximize {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                },
                duals: vec![0.0; m],
                pivots: tab.pivots,
            });
        }

        // Duals: y_i = c_B B^-1 e_i = -(reduced cost of the unit column of row i).
        let d = tab.reduced_costs(&cost2);
        let duals = (0..m)
            .map(|i| {
                let (col, unit_sign) = match rels[i] {
                    Relation::Le => (slack_col[i], 1.0),
                    _ => (art_col[i], 1.0),
                };
                let y_norm = col.map_or(0.0, |c| -d[c] * unit_sign);
                flip * sign[i] * y_norm
            })
            .collect();

        Ok(LpSolution {
            status: LpStatus::Optimal,
            x,
            objective,
            duals,
            pivots: tab.pivots,
        })
    }
}

// ---------------------------------------------------------------- Tier-3 credal bounds

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CredalBounds {
    pub lower: f64,
    pub upper: f64,
    pub lower_witness: Vec<f64>,
    pub upper_witness: Vec<f64>,
}

impl CredalBounds {
    pub fn width(&self) -> f64 {
        self.upper - self.lower
    }
}

/// Indicator vector for an event over `n` atoms.
pub fn event_mask(n: usize, atoms: &[usize]) -> Vec<f64> {
    (0..n).map(|i| if atoms.contains(&i) { 1.0 } else { 0.0 }).collect()
}

/// `lo <= P(event) <= hi`.
pub fn probability_between(event: &[f64], lo: f64, hi: f64) -> Vec<LpConstraint> {
    vec![
        LpConstraint::ge(event.to_vec(), lo),
        LpConstraint::le(event.to_vec(), hi),
    ]
}

/// `P(b | a) >= p`, linearised as `P(a and b) - p * P(a) >= 0`.
pub fn conditional_at_least(a: &[f64], b: &[f64], p: f64) -> LpConstraint {
    let coeffs = a
        .iter()
        .zip(b)
        .map(|(&ai, &bi)| ai * bi - p * ai)
        .collect();
    LpConstraint::ge(coeffs, 0.0)
}

/// Lower / upper expectation of `query` over all distributions on `num_atoms` atoms that satisfy
/// `constraints` (normalization `sum p = 1`, `p >= 0` added automatically).
pub fn credal_envelope(
    num_atoms: usize,
    constraints: &[LpConstraint],
    query: &[f64],
) -> Result<CredalBounds, String> {
    if num_atoms == 0 || query.len() != num_atoms {
        return Err("Query length must equal the (non-zero) number of atoms.".into());
    }
    let build = |sense: Sense| {
        let mut lp = LinearProgram::new(sense, query.to_vec())
            .with(LpConstraint::eq(vec![1.0; num_atoms], 1.0));
        lp.constraints.extend(constraints.iter().cloned());
        lp
    };
    let lo = build(Sense::Minimize).solve()?;
    if lo.status == LpStatus::Infeasible {
        return Err("Credal set is empty: the probability constraints are mutually inconsistent.".into());
    }
    let hi = build(Sense::Maximize).solve()?;
    Ok(CredalBounds {
        lower: lo.objective,
        upper: hi.objective,
        lower_witness: lo.x,
        upper_witness: hi.x,
    })
}

// ---------------------------------------------------------------- Minimax regret

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegretAlternative {
    pub id: String,
    /// Attribute values f(a); utility is `w . f(a)`.
    pub features: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlternativeRegret {
    pub id: String,
    pub max_regret: f64,
    pub adversary: String,
    pub witness_weights: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinimaxRegretResult {
    pub recommended: String,
    pub minimax_regret: f64,
    /// True when the recommendation is optimal for every feasible weight vector.
    pub necessarily_optimal: bool,
    pub regrets: Vec<AlternativeRegret>,
}

/// Boutilier et al. (2006) minimax-regret recommendation over a weight polytope
/// `W = { w >= 0 : weight_constraints }`.
pub fn minimax_regret(
    alternatives: &[RegretAlternative],
    weight_constraints: &[LpConstraint],
) -> Result<MinimaxRegretResult, String> {
    let Some(first) = alternatives.first() else {
        return Err("Need at least one alternative.".into());
    };
    let d = first.features.len();
    if alternatives.iter().any(|a| a.features.len() != d) {
        return Err("All alternatives need the same number of features.".into());
    }
    let mut regrets = Vec::with_capacity(alternatives.len());
    for a in alternatives {
        let mut worst = AlternativeRegret {
            id: a.id.clone(),
            max_regret: 0.0,
            adversary: a.id.clone(),
            witness_weights: Vec::new(),
        };
        for b in alternatives {
            if b.id == a.id {
                continue;
            }
            let diff: Vec<f64> = b.features.iter().zip(&a.features).map(|(x, y)| x - y).collect();
            let mut lp = LinearProgram::new(Sense::Maximize, diff);
            lp.constraints.extend(weight_constraints.iter().cloned());
            let sol = lp.solve()?;
            match sol.status {
                LpStatus::Infeasible => {
                    return Err("Weight polytope W is empty: preference constraints conflict.".into());
                }
                LpStatus::Unbounded => {
                    return Err("Weight polytope W is unbounded: add a normalization constraint.".into());
                }
                LpStatus::Optimal => {
                    if sol.objective > worst.max_regret + LP_EPS || worst.witness_weights.is_empty() {
                        if sol.objective > worst.max_regret + LP_EPS {
                            worst.max_regret = sol.objective;
                            worst.adversary = b.id.clone();
                        }
                        worst.witness_weights = sol.x;
                    }
                }
            }
        }
        regrets.push(worst);
    }
    let best = regrets
        .iter()
        .min_by(|x, y| x.max_regret.total_cmp(&y.max_regret))
        .cloned()
        .ok_or("no alternatives")?;
    Ok(MinimaxRegretResult {
        recommended: best.id.clone(),
        minimax_regret: best.max_regret,
        necessarily_optimal: best.max_regret <= 1e-7,
        regrets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-7
    }

    #[test]
    fn textbook_maximization_with_duals() {
        // max 3x + 5y s.t. x <= 4, 2y <= 12, 3x + 2y <= 18  -> (2, 6), z = 36
        let lp = LinearProgram::new(Sense::Maximize, vec![3.0, 5.0])
            .with(LpConstraint::le(vec![1.0, 0.0], 4.0))
            .with(LpConstraint::le(vec![0.0, 2.0], 12.0))
            .with(LpConstraint::le(vec![3.0, 2.0], 18.0));
        let s = lp.solve().unwrap();
        assert_eq!(s.status, LpStatus::Optimal);
        assert!(close(s.objective, 36.0));
        assert!(close(s.x[0], 2.0) && close(s.x[1], 6.0));
        // Known shadow prices: (0, 1.5, 1).
        assert!(close(s.duals[0], 0.0));
        assert!(close(s.duals[1], 1.5));
        assert!(close(s.duals[2], 1.0));
    }

    #[test]
    fn two_phase_minimization_with_ge_and_eq() {
        // min 2x + 3y s.t. x + y >= 4, x - y = 1 (written as -x + y = -1), x,y >= 0 -> (2.5, 1.5)
        let lp = LinearProgram::new(Sense::Minimize, vec![2.0, 3.0])
            .with(LpConstraint::ge(vec![1.0, 1.0], 4.0))
            .with(LpConstraint::eq(vec![-1.0, 1.0], -1.0));
        let s = lp.solve().unwrap();
        assert_eq!(s.status, LpStatus::Optimal);
        assert!(close(s.x[0], 2.5) && close(s.x[1], 1.5));
        assert!(close(s.objective, 9.5));
        // d obj / d(rhs of x+y>=4) = 2.5 ; d obj / d(rhs of -x+y=-1) = 0.5
        assert!(close(s.duals[0], 2.5), "{:?}", s.duals);
        assert!(close(s.duals[1], 0.5), "{:?}", s.duals);
    }

    #[test]
    fn detects_infeasible_and_unbounded() {
        let inf = LinearProgram::new(Sense::Minimize, vec![1.0])
            .with(LpConstraint::ge(vec![1.0], 5.0))
            .with(LpConstraint::le(vec![1.0], 3.0));
        assert_eq!(inf.solve().unwrap().status, LpStatus::Infeasible);
        let unb = LinearProgram::new(Sense::Maximize, vec![1.0, 1.0])
            .with(LpConstraint::ge(vec![1.0, -1.0], 0.0));
        assert_eq!(unb.solve().unwrap().status, LpStatus::Unbounded);
        assert!(LinearProgram::new(Sense::Minimize, vec![1.0])
            .with(LpConstraint::le(vec![1.0, 2.0], 1.0))
            .solve()
            .is_err());
    }

    #[test]
    fn degenerate_redundant_equalities() {
        // x + y = 1 twice (redundant) -> artificial stays basic at zero level.
        let lp = LinearProgram::new(Sense::Maximize, vec![1.0, 2.0])
            .with(LpConstraint::eq(vec![1.0, 1.0], 1.0))
            .with(LpConstraint::eq(vec![2.0, 2.0], 2.0));
        let s = lp.solve().unwrap();
        assert_eq!(s.status, LpStatus::Optimal);
        assert!(close(s.objective, 2.0));
    }

    #[test]
    fn credal_envelope_of_imprecise_beliefs() {
        // Atoms: (A,B) in {11, 10, 01, 00}. P(A) in [0.3, 0.5]; P(B|A) >= 0.8.
        let a = event_mask(4, &[0, 1]);
        let b = event_mask(4, &[0, 2]);
        let ab = event_mask(4, &[0]);
        let mut cons = probability_between(&a, 0.3, 0.5);
        cons.push(conditional_at_least(&a, &b, 0.8));
        let env = credal_envelope(4, &cons, &ab).unwrap();
        assert!(close(env.lower, 0.24), "{env:?}");
        assert!(close(env.upper, 0.5), "{env:?}");
        let env_b = credal_envelope(4, &cons, &b).unwrap();
        assert!(close(env_b.lower, 0.24));
        assert!(close(env_b.upper, 1.0));
        assert!(env.width() > 0.0);

        let bad = probability_between(&a, 0.7, 0.2);
        assert!(credal_envelope(4, &bad, &ab).is_err());
    }

    #[test]
    fn boutilier_minimax_regret() {
        // Two criteria, w1 + w2 = 1, w1 >= w2 (criterion 1 at least as important).
        let alts = vec![
            RegretAlternative { id: "a".into(), features: vec![1.0, 0.0] },
            RegretAlternative { id: "b".into(), features: vec![0.0, 1.0] },
            RegretAlternative { id: "c".into(), features: vec![0.6, 0.6] },
        ];
        let w = vec![
            LpConstraint::eq(vec![1.0, 1.0], 1.0),
            LpConstraint::ge(vec![1.0, -1.0], 0.0),
        ];
        let r = minimax_regret(&alts, &w).unwrap();
        // MR(a) = max_w w.(c-a) = max(-0.4 w1 + 0.6 w2) at w=(.5,.5) -> 0.1
        // MR(c) = max_w w.(a-c) = max(0.4 w1 - 0.6 w2) at w=(1,0) -> 0.4
        // MR(b) = max_w w.(a-b) = 1
        assert_eq!(r.recommended, "a");
        assert!(close(r.minimax_regret, 0.1));
        assert!(!r.necessarily_optimal);
        let rb = r.regrets.iter().find(|x| x.id == "b").unwrap();
        assert!(close(rb.max_regret, 1.0));
        assert_eq!(rb.adversary, "a");

        // Fully specified weights: a is necessarily optimal.
        let exact = vec![LpConstraint::eq(vec![1.0, 0.0], 1.0), LpConstraint::eq(vec![0.0, 1.0], 0.0)];
        let r = minimax_regret(&alts, &exact).unwrap();
        assert_eq!(r.recommended, "a");
        assert!(r.necessarily_optimal);
    }
}
