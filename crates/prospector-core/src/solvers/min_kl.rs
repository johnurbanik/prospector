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

use serde::{Deserialize, Serialize};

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

pub fn solve_min_kl(
    prior: &[f64],
    constraints: &[LinearBeliefConstraint],
    max_iters: usize,
    tol: f64,
) -> Result<MinKlSolution, String> {
    let n = prior.len();
    if n == 0 {
        return Err("Prior distribution cannot be empty.".to_string());
    }
    let prior_sum: f64 = prior.iter().sum();
    if prior_sum <= 0.0 || prior.iter().any(|&v| v < 0.0) {
        return Err("Prior must be non-negative with positive total mass.".to_string());
    }
    let q: Vec<f64> = prior.iter().map(|&v| v / prior_sum).collect();

    let m = constraints.len();
    for c in constraints {
        if c.feature.len() != n {
            return Err(format!(
                "Constraint '{}' feature length ({}) != prior length ({n}).",
                c.label,
                c.feature.len()
            ));
        }
    }
    if m == 0 {
        return Ok(MinKlSolution {
            posterior: q,
            dual_multipliers: Vec::new(),
            kl_divergence_nats: 0.0,
            max_residual: 0.0,
            iterations: 0,
            converged: true,
        });
    }

    let mut lambda = vec![0.0f64; m];
    let eval = |lam: &[f64]| -> (f64, Vec<f64>, Vec<f64>) {
        let mut logits = vec![0.0f64; n];
        let mut max_logit = f64::NEG_INFINITY;
        for i in 0..n {
            if q[i] <= 0.0 {
                logits[i] = f64::NEG_INFINITY;
                continue;
            }
            let mut z = q[i].ln();
            for k in 0..m {
                z += lam[k] * constraints[k].feature[i];
            }
            logits[i] = z;
            if z > max_logit {
                max_logit = z;
            }
        }
        let mut exp_sum = 0.0;
        let mut p = vec![0.0f64; n];
        for i in 0..n {
            if logits[i].is_finite() {
                let e = (logits[i] - max_logit).exp();
                p[i] = e;
                exp_sum += e;
            }
        }
        for v in &mut p {
            *v /= exp_sum;
        }
        let log_z = max_logit + exp_sum.ln();
        let dot: f64 = (0..m).map(|k| lam[k] * constraints[k].target).sum();
        let obj = log_z - dot;

        let mut grad = vec![0.0f64; m];
        for k in 0..m {
            let exp_fk: f64 = (0..n).map(|i| p[i] * constraints[k].feature[i]).sum();
            grad[k] = exp_fk - constraints[k].target;
        }
        (obj, p, grad)
    };

    let mut converged = false;
    let mut iters = 0;
    for iter in 0..max_iters {
        iters = iter + 1;
        let (obj, p, grad) = eval(&lambda);
        let max_res = grad.iter().map(|g| g.abs()).fold(0.0f64, f64::max);
        if max_res <= tol {
            converged = true;
            break;
        }

        // Covariance Hessian H_{jk} = Cov_p(f_j, f_k) + tiny ridge for numerical stability
        let means: Vec<f64> = (0..m)
            .map(|k| (0..n).map(|i| p[i] * constraints[k].feature[i]).sum())
            .collect();
        let mut hess = vec![vec![0.0f64; m]; m];
        for j in 0..m {
            for k in j..m {
                let cov: f64 = (0..n)
                    .map(|i| {
                        p[i] * (constraints[j].feature[i] - means[j])
                            * (constraints[k].feature[i] - means[k])
                    })
                    .sum();
                hess[j][k] = cov;
                hess[k][j] = cov;
            }
            hess[j][j] += 1e-9;
        }

        let neg_grad: Vec<f64> = grad.iter().map(|&g| -g).collect();
        let step = match solve_linear_system(&hess, &neg_grad) {
            Some(s) => s,
            None => neg_grad,
        };

        // Backtracking Armijo line search on the strictly convex dual
        let mut alpha = 1.0;
        let slope: f64 = (0..m).map(|k| grad[k] * step[k]).sum();
        while alpha > 1e-8 {
            let cand: Vec<f64> = (0..m).map(|k| lambda[k] + alpha * step[k]).collect();
            let (cand_obj, _, _) = eval(&cand);
            if cand_obj.is_finite() && cand_obj <= obj + 1e-4 * alpha * slope {
                lambda = cand;
                break;
            }
            alpha *= 0.5;
        }
        if alpha <= 1e-8 {
            break;
        }
    }

    let (_, posterior, grad) = eval(&lambda);
    let max_residual = grad.iter().map(|g| g.abs()).fold(0.0f64, f64::max);
    let kl_divergence_nats: f64 = (0..n)
        .filter(|&i| posterior[i] > 0.0 && q[i] > 0.0)
        .map(|i| posterior[i] * (posterior[i] / q[i]).ln())
        .sum();

    Ok(MinKlSolution {
        posterior,
        dual_multipliers: lambda,
        kl_divergence_nats,
        max_residual,
        iterations: iters,
        converged: converged || max_residual <= tol,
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
