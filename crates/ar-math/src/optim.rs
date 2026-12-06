use ar_core::{ArError, ArResult};
use nalgebra as na;

#[derive(Debug, Clone, Copy)]
pub enum RobustKernel {
    L2,
    Huber(f64),
    Cauchy(f64),
}

impl RobustKernel {
    pub fn weight(self, residual_norm: f64) -> f64 {
        match self {
            Self::L2 => 1.0,
            Self::Huber(delta) => {
                if residual_norm <= delta {
                    1.0
                } else {
                    delta / residual_norm.max(1e-12)
                }
            }
            Self::Cauchy(c) => {
                let s = residual_norm / c.max(1e-12);
                1.0 / (1.0 + s * s)
            }
        }
    }
}

pub trait NonlinearLeastSquares {
    fn residual_and_jacobian(
        &self,
        params: &na::DVector<f64>,
    ) -> ArResult<(na::DVector<f64>, na::DMatrix<f64>)>;
}

#[derive(Debug, Clone, Copy)]
pub struct LmConfig {
    pub max_iters: usize,
    pub initial_lambda: f64,
    pub step_tol: f64,
    pub grad_tol: f64,
    pub kernel: RobustKernel,
}

impl Default for LmConfig {
    fn default() -> Self {
        Self {
            max_iters: 50,
            initial_lambda: 1e-3,
            step_tol: 1e-8,
            grad_tol: 1e-8,
            kernel: RobustKernel::L2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LmSolution {
    pub params: na::DVector<f64>,
    pub final_cost: f64,
    pub iterations: usize,
    pub converged: bool,
}

pub struct LevenbergMarquardt;

impl LevenbergMarquardt {
    pub fn solve<P: NonlinearLeastSquares>(
        problem: &P,
        initial: na::DVector<f64>,
        cfg: &LmConfig,
    ) -> ArResult<LmSolution> {
        let mut x = initial;
        let mut lambda = cfg.initial_lambda;
        let (mut r, mut j) = problem.residual_and_jacobian(&x)?;
        let mut cost = weighted_cost(&r, cfg.kernel);
        let mut converged = false;
        let mut iters = 0;

        for iter in 0..cfg.max_iters {
            iters = iter + 1;
            let p = x.len();
            let weights = r.map(|ri| cfg.kernel.weight(ri.abs()));
            let mut wj = j.clone();
            let mut wr = r.clone();
            for row in 0..r.len() {
                let sw = weights[row].sqrt();
                wr[row] *= sw;
                for col in 0..p {
                    wj[(row, col)] *= sw;
                }
            }

            let jt = wj.transpose();
            let grad = &jt * &wr;
            if grad.amax() < cfg.grad_tol {
                converged = true;
                break;
            }

            let mut h = &jt * &wj;
            for i in 0..p {
                let d = h[(i, i)].max(1e-6);
                h[(i, i)] += lambda * d;
            }

            let rhs = -&grad;
            let delta = if let Some(chol) = h.clone().cholesky() {
                chol.solve(&rhs)
            } else {
                h.svd(true, true).solve(&rhs, 1e-10).map_err(|e| {
                    ArError::NumericalDegeneracy(format!("LM linear solve failed: {e}"))
                })?
            };

            if delta.norm() < cfg.step_tol * (x.norm() + cfg.step_tol) {
                converged = true;
                break;
            }

            let candidate = &x + &delta;
            let (cand_r, cand_j) = problem.residual_and_jacobian(&candidate)?;
            let cand_cost = weighted_cost(&cand_r, cfg.kernel);
            if cand_cost < cost {
                x = candidate;
                r = cand_r;
                j = cand_j;
                cost = cand_cost;
                lambda = (lambda * 0.3).max(1e-10);
            } else {
                lambda = (lambda * 5.0).min(1e10);
            }
        }

        Ok(LmSolution {
            params: x,
            final_cost: cost,
            iterations: iters,
            converged,
        })
    }
}

fn weighted_cost(r: &na::DVector<f64>, kernel: RobustKernel) -> f64 {
    0.5 * r
        .iter()
        .map(|&ri| kernel.weight(ri.abs()) * ri * ri)
        .sum::<f64>()
}

#[derive(Debug, Clone, Copy)]
pub struct AdamConfig {
    pub lr: f32,
    pub beta1: f32,
    pub beta2: f32,
    pub eps: f32,
}

impl Default for AdamConfig {
    fn default() -> Self {
        Self {
            lr: 1e-2,
            beta1: 0.9,
            beta2: 0.999,
            eps: 1e-8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdamState {
    pub m: Vec<f32>,
    pub v: Vec<f32>,
    pub step: u64,
}

impl AdamState {
    pub fn new(len: usize) -> Self {
        Self {
            m: vec![0.0; len],
            v: vec![0.0; len],
            step: 0,
        }
    }

    pub fn step_in_place(&mut self, params: &mut [f32], grads: &[f32], cfg: &AdamConfig) {
        self.step += 1;
        let t = self.step as f32;
        let bc1 = 1.0 - cfg.beta1.powf(t);
        let bc2 = 1.0 - cfg.beta2.powf(t);
        for i in 0..params.len().min(grads.len()) {
            let g = grads[i];
            if !g.is_finite() {
                continue;
            }
            self.m[i] = cfg.beta1 * self.m[i] + (1.0 - cfg.beta1) * g;
            self.v[i] = cfg.beta2 * self.v[i] + (1.0 - cfg.beta2) * g * g;
            let m_hat = self.m[i] / bc1;
            let v_hat = self.v[i] / bc2;
            params[i] -= cfg.lr * m_hat / (v_hat.sqrt() + cfg.eps);
        }
    }
}

pub fn numerical_gradient<F>(f: F, x: &[f64], h: f64) -> Vec<f64>
where
    F: Fn(&[f64]) -> f64,
{
    let mut grad = vec![0.0; x.len()];
    let mut xp = x.to_vec();
    for i in 0..x.len() {
        let orig = xp[i];
        xp[i] = orig + h;
        let fp = f(&xp);
        xp[i] = orig - h;
        let fm = f(&xp);
        xp[i] = orig;
        grad[i] = (fp - fm) / (2.0 * h);
    }
    grad
}

pub fn numerical_jacobian<F>(f: F, x: &na::DVector<f64>, h: f64) -> na::DMatrix<f64>
where
    F: Fn(&na::DVector<f64>) -> na::DVector<f64>,
{
    let y0 = f(x);
    let m = y0.len();
    let n = x.len();
    let mut j = na::DMatrix::zeros(m, n);
    let mut xp = x.clone();
    for col in 0..n {
        let orig = xp[col];
        xp[col] = orig + h;
        let yp = f(&xp);
        xp[col] = orig - h;
        let ym = f(&xp);
        xp[col] = orig;
        let diff = (yp - ym) / (2.0 * h);
        j.set_column(col, &diff);
    }
    j
}

pub fn verify_gradient(analytical: &[f64], numerical: &[f64], rel_tol: f64) -> bool {
    analytical.iter().zip(numerical.iter()).all(|(&a, &n)| {
        let denom = a.abs().max(n.abs()).max(1e-6);
        (a - n).abs() / denom <= rel_tol
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quadratic2D;
    impl NonlinearLeastSquares for Quadratic2D {
        fn residual_and_jacobian(
            &self,
            x: &na::DVector<f64>,
        ) -> ArResult<(na::DVector<f64>, na::DMatrix<f64>)> {
            // Minimize 0.5 * ((x0 - 3)^2 + (x1 + 2)^2)
            let r = na::DVector::from_vec(vec![x[0] - 3.0, x[1] + 2.0]);
            let j = na::DMatrix::identity(2, 2);
            Ok((r, j))
        }
    }

    #[test]
    fn lm_and_adam_converge_and_gradient_matches() {
        let sol = LevenbergMarquardt::solve(
            &Quadratic2D,
            na::DVector::from_vec(vec![-10.0, 12.0]),
            &LmConfig::default(),
        )
        .unwrap();
        assert!(sol.converged);
        assert!((sol.params[0] - 3.0).abs() < 1e-6);
        assert!((sol.params[1] + 2.0).abs() < 1e-6);

        let mut p = [5.0_f32, -4.0_f32];
        let mut adam = AdamState::new(2);
        let cfg = AdamConfig {
            lr: 0.1,
            ..Default::default()
        };
        for _ in 0..200 {
            let grads = [2.0 * (p[0] - 1.5), 2.0 * (p[1] + 2.5)];
            adam.step_in_place(&mut p, &grads, &cfg);
        }
        assert!((p[0] - 1.5).abs() < 1e-2);
        assert!((p[1] + 2.5).abs() < 1e-2);

        let num = numerical_gradient(|v| v[0] * v[0] + 3.0 * v[1], &[2.5, -1.0], 1e-5);
        assert!(verify_gradient(&[5.0, 3.0], &num, 1e-5));
    }
}
