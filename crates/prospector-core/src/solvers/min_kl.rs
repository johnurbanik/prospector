//! Pure-Rust Dual-Newton Minimum-KL (MaxEnt) Belief Distribution Solver.
//!
//! Redeems 2020 Prospector's univariate belief solver without external C++/Python optimization
//! dependencies: solves
//!     min_p  D_KL(p || q)   s.t.  sum_i p_i = 1,  sum_i p_i * f_k(i) = target_k
//! via the smooth unconstrained Fenchel dual:
//!     min_lambda  log(sum_i q_i * exp(sum_k lambda_k * f_k(i))) - sum_k lambda_k * target_k
//!
//! Damped Newton converges to < 1e-10 in ~5-12 iterations (<0.1ms) and returns exact
//! dual multipliers `lambda` (shadow prices indicating tension / surprise of each belief).
//!
//! Soft beliefs: [`solve_min_kl_soft`] allows a slack `s_k = E_p[f_k] - target_k` per
//! constraint with an L2 (`w/2 s^2`) or Huber penalty. The dual gains the conjugate term
//! `phi*(-lambda)`: `lambda^2 / 2w` for L2, and the same with a box `|lambda| <= w * delta` for
//! Huber (solved by projected Newton). Large `|lambda_k|` pinpoints the beliefs under most tension.
//!
//! Infeasible beliefs: [`diagnose_beliefs`] proves infeasibility with the pure-Rust simplex,
//! extracts a minimal conflicting belief set with QuickXplain, and ranks every belief by its
//! dual shadow price under a stiff L2 relaxation.

use serde::{Deserialize, Serialize};

use crate::solvers::quickxplain::quickxplain;
use crate::solvers::simplex::{LinearProgram, LpConstraint, LpStatus, Sense};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearBeliefConstraint {
    pub label: String,
    /// Feature value f_k(i) on each support point / hypothesis i.
    pub feature: Vec<f64>,
    /// Target expectation E_p[f_k] (e.g., quantile probability mass or expected value).
    pub target: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinKlSolution {
    pub posterior: Vec<f64>,
    /// Exact Fenchel dual multipliers (shadow prices) for each constraint.
    pub dual_multipliers: Vec<f64>,
    pub kl_divergence_nats: f64,
    pub max_residual: f64,
    pub iterations: usize,
    pub converged: bool,
}

/// Per-constraint slack penalty.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SlackPenalty {
    /// Exact equality (no slack).
    #[default]
    Hard,
    /// `weight / 2 * s^2`.
    L2 { weight: f64 },
    /// Quadratic for `|s| <= delta`, linear beyond (robust to a wildly wrong belief).
    Huber { weight: f64, delta: f64 },
}

impl SlackPenalty {
    fn validate(&self) -> Result<(), String> {
        match *self {
            Self::Hard => Ok(()),
            Self::L2 { weight } if weight > 0.0 && weight.is_finite() => Ok(()),
            Self::Huber { weight, delta }
                if weight > 0.0 && weight.is_finite() && delta > 0.0 && delta.is_finite() =>
            {
                Ok(())
            }
            _ => Err(format!("Invalid slack penalty {self:?}: weights/deltas must be > 0.")),
        }
    }

    /// (psi(lambda), psi'(lambda), psi''(lambda)) for the conjugate term phi*(-lambda).
    fn conjugate(&self, lam: f64) -> (f64, f64, f64) {
        match *self {
            Self::Hard => (0.0, 0.0, 0.0),
            Self::L2 { weight } | Self::Huber { weight, .. } => {
                (lam * lam / (2.0 * weight), lam / weight, 1.0 / weight)
            }
        }
    }

    fn bound(&self) -> f64 {
        match *self {
            Self::Huber { weight, delta } => weight * delta,
            _ => f64::INFINITY,
        }
    }

    fn primal(&self, s: f64) -> f64 {
        match *self {
            Self::Hard => 0.0,
            Self::L2 { weight } => 0.5 * weight * s * s,
            Self::Huber { weight, delta } => {
                if s.abs() <= delta {
                    0.5 * weight * s * s
                } else {
                    weight * delta * (s.abs() - 0.5 * delta)
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoftMinKlSolution {
    pub solution: MinKlSolution,
    /// Realized slack `E_p[f_k] - target_k` per constraint.
    pub slacks: Vec<f64>,
    pub penalty_value: f64,
}

pub fn solve_min_kl(
    prior: &[f64],
    constraints: &[LinearBeliefConstraint],
    max_iters: usize,
    tol: f64,
) -> Result<MinKlSolution, String> {
    let penalties = vec![SlackPenalty::Hard; constraints.len()];
    Ok(dual_newton(prior, constraints, &penalties, max_iters, tol)?.solution)
}

/// Min-KL with per-constraint soft slack penalties (`penalties.len() == constraints.len()`).
pub fn solve_min_kl_soft(
    prior: &[f64],
    constraints: &[LinearBeliefConstraint],
    penalties: &[SlackPenalty],
    max_iters: usize,
    tol: f64,
) -> Result<SoftMinKlSolution, String> {
    if penalties.len() != constraints.len() {
        return Err(format!(
            "Got {} penalties for {} constraints.",
            penalties.len(),
            constraints.len()
        ));
    }
    penalties.iter().try_for_each(SlackPenalty::validate)?;
    dual_newton(prior, constraints, penalties, max_iters, tol)
}

fn normalize_prior(prior: &[f64]) -> Result<Vec<f64>, String> {
    if prior.is_empty() {
        return Err("Prior distribution cannot be empty.".to_string());
    }
    let prior_sum: f64 = prior.iter().sum();
    if prior_sum <= 0.0 || prior.iter().any(|&v| v < 0.0 || !v.is_finite()) {
        return Err("Prior must be non-negative with positive total mass.".to_string());
    }
    Ok(prior.iter().map(|&v| v / prior_sum).collect())
}

fn dual_newton(
    prior: &[f64],
    constraints: &[LinearBeliefConstraint],
    penalties: &[SlackPenalty],
    max_iters: usize,
    tol: f64,
) -> Result<SoftMinKlSolution, String> {
    let q = normalize_prior(prior)?;
    let n = q.len();
    let m = constraints.len();
    if !tol.is_finite() || tol < 0.0 {
        return Err("Tolerance must be finite and non-negative.".to_string());
    }
    for c in constraints {
        if c.feature.len() != n {
            return Err(format!(
                "Constraint '{}' feature length ({}) != prior length ({n}).",
                c.label,
                c.feature.len()
            ));
        }
        if !c.target.is_finite() {
            return Err(format!(
                "Constraint '{}' target must be finite, got {:?}.",
                c.label, c.target
            ));
        }
        if let Some((i, v)) = c.feature.iter().enumerate().find(|(_, v)| !v.is_finite()) {
            return Err(format!(
                "Constraint '{}' feature[{i}] must be finite, got {v:?}.",
                c.label
            ));
        }
    }
    if m == 0 {
        return Ok(SoftMinKlSolution {
            solution: MinKlSolution {
                posterior: q,
                dual_multipliers: Vec::new(),
                kl_divergence_nats: 0.0,
                max_residual: 0.0,
                iterations: 0,
                converged: true,
            },
            slacks: Vec::new(),
            penalty_value: 0.0,
        });
    }

    let bounds: Vec<f64> = penalties.iter().map(SlackPenalty::bound).collect();
    let clamp = |lam: &mut [f64]| {
        for (l, b) in lam.iter_mut().zip(&bounds) {
            *l = l.clamp(-b, *b);
        }
    };

    // Returns (dual objective, posterior, gradient).
    let eval = |lam: &[f64]| -> (f64, Vec<f64>, Vec<f64>) {
        let mut logits = vec![f64::NEG_INFINITY; n];
        let mut max_logit = f64::NEG_INFINITY;
        for i in 0..n {
            if q[i] <= 0.0 {
                continue;
            }
            let z = q[i].ln() + (0..m).map(|k| lam[k] * constraints[k].feature[i]).sum::<f64>();
            logits[i] = z;
            max_logit = max_logit.max(z);
        }
        let mut p = vec![0.0f64; n];
        let mut exp_sum = 0.0;
        for i in 0..n {
            if logits[i].is_finite() {
                p[i] = (logits[i] - max_logit).exp();
                exp_sum += p[i];
            }
        }
        for v in &mut p {
            *v /= exp_sum;
        }
        let log_z = max_logit + exp_sum.ln();
        let mut obj = log_z;
        let mut grad = vec![0.0f64; m];
        for k in 0..m {
            let (psi, dpsi, _) = penalties[k].conjugate(lam[k]);
            obj += psi - lam[k] * constraints[k].target;
            let exp_fk: f64 = (0..n).map(|i| p[i] * constraints[k].feature[i]).sum();
            grad[k] = exp_fk - constraints[k].target + dpsi;
        }
        (obj, p, grad)
    };

    // Projected gradient (zero where a Huber box is active and the gradient pushes outward).
    let projected = |lam: &[f64], grad: &[f64]| -> Vec<f64> {
        (0..m)
            .map(|k| {
                let at_hi = lam[k] >= bounds[k] - 1e-12 && grad[k] < 0.0;
                let at_lo = lam[k] <= -bounds[k] + 1e-12 && grad[k] > 0.0;
                if at_hi || at_lo { 0.0 } else { grad[k] }
            })
            .collect()
    };

    let mut lambda = vec![0.0f64; m];
    let mut converged = false;
    let mut iters = 0;
    for iter in 0..max_iters {
        iters = iter + 1;
        let (obj, p, grad) = eval(&lambda);
        let pg = projected(&lambda, &grad);
        if pg.iter().map(|g| g.abs()).fold(0.0f64, f64::max) <= tol {
            converged = true;
            break;
        }

        // Hessian: Cov_p(f_j, f_k) + diag(psi'') + tiny ridge, restricted to free coordinates.
        let free: Vec<usize> = (0..m).filter(|&k| pg[k] != 0.0 || grad[k] == 0.0).collect();
        let means: Vec<f64> = (0..m)
            .map(|k| (0..n).map(|i| p[i] * constraints[k].feature[i]).sum())
            .collect();
        let mut hess = vec![vec![0.0f64; free.len()]; free.len()];
        for (a, &j) in free.iter().enumerate() {
            for (b, &k) in free.iter().enumerate().skip(a) {
                let cov: f64 = (0..n)
                    .map(|i| {
                        p[i] * (constraints[j].feature[i] - means[j])
                            * (constraints[k].feature[i] - means[k])
                    })
                    .sum();
                hess[a][b] = cov;
                hess[b][a] = cov;
            }
            hess[a][a] += penalties[j].conjugate(lambda[j]).2 + 1e-9;
        }
        let neg_grad: Vec<f64> = free.iter().map(|&k| -grad[k]).collect();
        let step_free = solve_linear_system(&hess, &neg_grad).unwrap_or(neg_grad);
        let mut step = vec![0.0f64; m];
        for (a, &k) in free.iter().enumerate() {
            step[k] = step_free[a];
        }

        // Projected backtracking Armijo line search on the convex dual.
        let mut alpha = 1.0;
        let mut accepted = false;
        while alpha > 1e-10 {
            let mut cand: Vec<f64> = (0..m).map(|k| lambda[k] + alpha * step[k]).collect();
            clamp(&mut cand);
            let decrease: f64 = (0..m).map(|k| grad[k] * (cand[k] - lambda[k])).sum();
            let (cand_obj, _, _) = eval(&cand);
            if cand_obj.is_finite() && cand_obj <= obj + 1e-4 * decrease {
                lambda = cand;
                accepted = true;
                break;
            }
            alpha *= 0.5;
        }
        if !accepted {
            break;
        }
    }

    let (_, posterior, grad) = eval(&lambda);
    let pg = projected(&lambda, &grad);
    let max_residual = pg.iter().map(|g| g.abs()).fold(0.0f64, f64::max);
    let kl_divergence_nats: f64 = (0..n)
        .filter(|&i| posterior[i] > 0.0 && q[i] > 0.0)
        .map(|i| posterior[i] * (posterior[i] / q[i]).ln())
        .sum();
    let slacks: Vec<f64> = constraints
        .iter()
        .map(|c| (0..n).map(|i| posterior[i] * c.feature[i]).sum::<f64>() - c.target)
        .collect();
    let penalty_value = penalties
        .iter()
        .zip(&slacks)
        .map(|(pen, &s)| pen.primal(s))
        .sum();

    Ok(SoftMinKlSolution {
        solution: MinKlSolution {
            posterior,
            dual_multipliers: lambda,
            kl_divergence_nats,
            max_residual,
            iterations: iters,
            converged: converged || max_residual <= tol,
        },
        slacks,
        penalty_value,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeliefTension {
    pub label: String,
    pub shadow_price: f64,
    /// How far the relaxed posterior had to move away from this belief's target.
    pub slack: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BeliefDiagnosis {
    /// Hard constraints satisfiable with full-support posterior.
    Consistent { solution: MinKlSolution },
    /// Satisfiable only by zeroing prior-supported mass: the dual diverges.
    BoundaryOnly {
        solution: MinKlSolution,
        note: String,
    },
    /// No distribution on the prior's support satisfies the beliefs.
    Infeasible {
        minimal_conflict: Vec<String>,
        tension: Vec<BeliefTension>,
        relaxed: SoftMinKlSolution,
    },
}

/// Exact LP feasibility of the hard belief set on the prior's support.
fn beliefs_feasible(q: &[f64], constraints: &[&LinearBeliefConstraint]) -> bool {
    let support: Vec<usize> = (0..q.len()).filter(|&i| q[i] > 0.0).collect();
    let mut lp = LinearProgram::new(Sense::Minimize, vec![0.0; support.len()])
        .with(LpConstraint::eq(vec![1.0; support.len()], 1.0));
    for c in constraints {
        lp = lp.with(LpConstraint::eq(
            support.iter().map(|&i| c.feature[i]).collect(),
            c.target,
        ));
    }
    matches!(lp.solve(), Ok(s) if s.status == LpStatus::Optimal)
}

/// Solve the beliefs exactly if possible; otherwise explain *why* they conflict.
pub fn diagnose_beliefs(
    prior: &[f64],
    constraints: &[LinearBeliefConstraint],
    max_iters: usize,
    tol: f64,
) -> Result<BeliefDiagnosis, String> {
    let q = normalize_prior(prior)?;
    let hard = solve_min_kl(prior, constraints, max_iters, tol)?;
    // A supported outcome squeezed to (numerically) zero mass means lambda is running off to
    // infinity: the solution lies on the boundary of the simplex.
    let squeezed = q
        .iter()
        .zip(&hard.posterior)
        .any(|(&qi, &pi)| qi > 0.0 && pi / qi < 1e-9);
    if hard.converged && !squeezed {
        return Ok(BeliefDiagnosis::Consistent { solution: hard });
    }
    let all: Vec<&LinearBeliefConstraint> = constraints.iter().collect();
    if beliefs_feasible(&q, &all) {
        return Ok(BeliefDiagnosis::BoundaryOnly {
            solution: hard,
            note: "Beliefs are satisfiable only by assigning zero probability to some prior-supported outcomes; dual multipliers diverge.".into(),
        });
    }

    let conflict = quickxplain(&[], &all, &mut |subset: &[&LinearBeliefConstraint]| {
        beliefs_feasible(&q, subset)
    })
    .map_err(str::to_string)?;

    let stiff = vec![SlackPenalty::L2 { weight: 1e3 }; constraints.len()];
    let relaxed = dual_newton(prior, constraints, &stiff, max_iters.max(200), tol)?;
    let mut tension: Vec<BeliefTension> = constraints
        .iter()
        .zip(&relaxed.solution.dual_multipliers)
        .zip(&relaxed.slacks)
        .map(|((c, &lam), &s)| BeliefTension {
            label: c.label.clone(),
            shadow_price: lam,
            slack: s,
        })
        .collect();
    tension.sort_by(|a, b| b.shadow_price.abs().total_cmp(&a.shadow_price.abs()));

    Ok(BeliefDiagnosis::Infeasible {
        minimal_conflict: conflict.into_iter().map(|c| c.label.clone()).collect(),
        tension,
        relaxed,
    })
}

/// Gaussian elimination with partial pivoting for small dense systems (m <= 30).
fn solve_linear_system(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let m = b.len();
    let mut aug: Vec<Vec<f64>> = (0..m)
        .map(|i| {
            let mut row = a[i].clone();
            row.push(b[i]);
            row
        })
        .collect();

    for col in 0..m {
        let mut pivot = col;
        for row in (col + 1)..m {
            if aug[row][col].abs() > aug[pivot][col].abs() {
                pivot = row;
            }
        }
        if aug[pivot][col].abs() < 1e-14 {
            return None;
        }
        aug.swap(col, pivot);
        let diag = aug[col][col];
        for row in (col + 1)..m {
            let factor = aug[row][col] / diag;
            for k in col..=m {
                aug[row][k] -= factor * aug[col][k];
            }
        }
    }

    let mut x = vec![0.0f64; m];
    for i in (0..m).rev() {
        let mut sum = aug[i][m];
        for j in (i + 1)..m {
            sum -= aug[i][j] * x[j];
        }
        x[i] = sum / aug[i][i];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn support() -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let prior = vec![1.0; 10];
        let x: Vec<f64> = (1..=10).map(f64::from).collect();
        let low: Vec<f64> = (1..=10).map(|i| if i <= 5 { 1.0 } else { 0.0 }).collect();
        (prior, x, low)
    }

    fn belief(label: &str, feature: &[f64], target: f64) -> LinearBeliefConstraint {
        LinearBeliefConstraint {
            label: label.into(),
            feature: feature.to_vec(),
            target,
        }
    }

    #[test]
    fn l2_slack_interpolates_between_prior_and_hard_fit() {
        let (prior, x, _) = support();
        let c = vec![belief("mean", &x, 8.0)];
        let hard = solve_min_kl(&prior, &c, 100, 1e-10).unwrap();
        let soft = solve_min_kl_soft(&prior, &c, &[SlackPenalty::L2 { weight: 1.0 }], 100, 1e-10).unwrap();
        let mean = |p: &[f64]| p.iter().zip(&x).map(|(a, b)| a * b).sum::<f64>();
        let m_soft = mean(&soft.solution.posterior);
        assert!(soft.solution.converged);
        assert!(m_soft > 5.5 && m_soft < 8.0);
        assert!((mean(&hard.posterior) - 8.0).abs() < 1e-8);
        // KKT: slack = -lambda / w
        assert!((soft.slacks[0] + soft.solution.dual_multipliers[0]).abs() < 1e-8);
        assert!(soft.solution.kl_divergence_nats < hard.kl_divergence_nats);
    }

    #[test]
    fn huber_caps_the_pull_of_an_outlier_belief() {
        let (prior, x, _) = support();
        let c = vec![belief("mean", &x, 9.5)];
        let l2 = solve_min_kl_soft(&prior, &c, &[SlackPenalty::L2 { weight: 2.0 }], 200, 1e-10).unwrap();
        let hub = solve_min_kl_soft(
            &prior,
            &c,
            &[SlackPenalty::Huber { weight: 2.0, delta: 0.25 }],
            200,
            1e-10,
        )
        .unwrap();
        assert!(hub.solution.converged, "{hub:?}");
        // Huber bounds the multiplier at w*delta = 0.5.
        assert!(hub.solution.dual_multipliers[0].abs() <= 0.5 + 1e-12);
        assert!(hub.solution.dual_multipliers[0].abs() < l2.solution.dual_multipliers[0].abs());
        assert!(hub.slacks[0].abs() > l2.slacks[0].abs());
    }

    #[test]
    fn diagnoses_conflicting_beliefs_with_minimal_core_and_shadow_prices() {
        let (prior, x, low) = support();
        let c = vec![
            belief("E[X] = 8", &x, 8.0),
            belief("P(X<=5) = 0.7", &low, 0.7),
            belief("P(X<=5) >= nothing (benign)", &[1.0; 10], 1.0),
        ];
        match diagnose_beliefs(&prior, &c, 60, 1e-10).unwrap() {
            BeliefDiagnosis::Infeasible {
                minimal_conflict,
                tension,
                relaxed,
            } => {
                assert_eq!(minimal_conflict, vec!["E[X] = 8", "P(X<=5) = 0.7"]);
                assert_eq!(tension.len(), 3);
                assert!(tension[2].label.contains("benign"));
                assert!(relaxed.solution.converged);
                assert!(tension[0].shadow_price.abs() > 1e-3);
            }
            other => panic!("expected infeasible, got {other:?}"),
        }

        let ok = vec![belief("E[X] = 7", &x, 7.0)];
        assert!(matches!(
            diagnose_beliefs(&prior, &ok, 60, 1e-10).unwrap(),
            BeliefDiagnosis::Consistent { .. }
        ));

        let boundary = vec![belief("P(X<=5) = 1", &low, 1.0)];
        assert!(matches!(
            diagnose_beliefs(&prior, &boundary, 60, 1e-10).unwrap(),
            BeliefDiagnosis::BoundaryOnly { .. }
        ));
    }

    #[test]
    fn rejects_bad_penalties() {
        let (prior, x, _) = support();
        let c = vec![belief("m", &x, 5.0)];
        assert!(solve_min_kl_soft(&prior, &c, &[SlackPenalty::L2 { weight: 0.0 }], 10, 1e-9).is_err());
        assert!(solve_min_kl_soft(&prior, &c, &[], 10, 1e-9).is_err());
    }
    #[test]
    fn rejects_nan_and_non_finite_inputs() {
        let prior = vec![1.0, 1.0, 1.0];
        let feat = vec![1.0, 2.0, 3.0];
        let nan_target = vec![LinearBeliefConstraint {
            label: "nan-target".into(),
            feature: feat.clone(),
            target: f64::NAN,
        }];
        assert!(solve_min_kl(&prior, &nan_target, 50, 1e-10).is_err());
        let inf_target = vec![LinearBeliefConstraint {
            label: "inf-target".into(),
            feature: feat.clone(),
            target: f64::INFINITY,
        }];
        assert!(solve_min_kl(&prior, &inf_target, 50, 1e-10).is_err());
        let nan_feature = vec![LinearBeliefConstraint {
            label: "nan-feature".into(),
            feature: vec![1.0, f64::NAN, 3.0],
            target: 2.0,
        }];
        assert!(solve_min_kl(&prior, &nan_feature, 50, 1e-10).is_err());
        assert!(solve_min_kl(&[1.0, f64::NAN, 1.0], &[], 50, 1e-10).is_err());
        assert!(solve_min_kl(&[1.0, f64::INFINITY, 1.0], &[], 50, 1e-10).is_err());
        assert!(solve_min_kl(&prior, &nan_target, 50, f64::NAN).is_err());
        // Soft path shares the same validation.
        assert!(solve_min_kl_soft(
            &prior,
            &nan_target,
            &[SlackPenalty::L2 { weight: 1.0 }],
            50,
            1e-10
        )
        .is_err());
    }

}
