use ar_core::{ArError, ArResult};
use glam::{Vec3, Vec4};
use nalgebra as na;

#[derive(Debug, Clone)]
pub struct SvdResult {
    pub u: na::DMatrix<f64>,
    pub singular_values: na::DVector<f64>,
    pub vt: na::DMatrix<f64>,
}

pub fn homogeneous_point(p: Vec3) -> Vec4 {
    Vec4::new(p.x, p.y, p.z, 1.0)
}

pub fn svd_decompose(a: &na::DMatrix<f64>) -> ArResult<SvdResult> {
    let svd = a.clone().svd(true, true);
    let u = svd
        .u
        .ok_or_else(|| ArError::NumericalDegeneracy("SVD U missing".to_string()))?;
    let vt = svd
        .v_t
        .ok_or_else(|| ArError::NumericalDegeneracy("SVD V^T missing".to_string()))?;
    Ok(SvdResult {
        u,
        singular_values: svd.singular_values,
        vt,
    })
}

/// Extract right singular vector corresponding to smallest singular value (DLT nullspace).
pub fn dlt_nullspace(a: &na::DMatrix<f64>) -> ArResult<na::DVector<f64>> {
    let svd = svd_decompose(a)?;
    let last_row = svd.vt.nrows().saturating_sub(1);
    let v_col = svd.vt.row(last_row).transpose();
    Ok(v_col)
}

pub fn condition_number(a: &na::DMatrix<f64>) -> ArResult<f64> {
    let svd = svd_decompose(a)?;
    let max_s = svd.singular_values.max();
    let min_s = svd.singular_values.min();
    if min_s <= 1e-15 {
        Ok(f64::INFINITY)
    } else {
        Ok(max_s / min_s)
    }
}

/// Project an approximate 3x3 rotation matrix onto SO(3) via SVD with det = +1.
pub fn project_to_so3(m: &na::Matrix3<f64>) -> ArResult<na::Matrix3<f64>> {
    let svd = m.svd(true, true);
    let u = svd
        .u
        .ok_or_else(|| ArError::NumericalDegeneracy("SO3 projection U missing".to_string()))?;
    let vt = svd
        .v_t
        .ok_or_else(|| ArError::NumericalDegeneracy("SO3 projection Vt missing".to_string()))?;
    let mut r = u * vt;
    if r.determinant() < 0.0 {
        let mut u_fix = u;
        u_fix.set_column(2, &(-u.column(2)));
        r = u_fix * vt;
    }
    Ok(r)
}

pub fn solve_symmetric_eigen(m: &na::Matrix3<f64>) -> (na::Vector3<f64>, na::Matrix3<f64>) {
    let sym = 0.5 * (m + m.transpose());
    let eig = sym.symmetric_eigen();
    (eig.eigenvalues, eig.eigenvectors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svd_reconstruction_and_so3_projection() {
        let a = na::DMatrix::from_row_slice(3, 3, &[3.0, 1.0, 0.0, 1.0, 4.0, 2.0, 0.0, 2.0, 5.0]);
        let res = svd_decompose(&a).unwrap();
        let sigma = na::DMatrix::from_diagonal(&res.singular_values);
        let recon = &res.u * sigma * &res.vt;
        assert!((a - recon).norm() < 1e-10);

        let noisy_r = na::Matrix3::new(1.01, -0.02, 0.01, 0.01, 0.99, -0.02, -0.01, 0.02, 1.02);
        let clean = project_to_so3(&noisy_r).unwrap();
        assert!((clean.determinant() - 1.0).abs() < 1e-12);
        assert!((clean.transpose() * clean - na::Matrix3::identity()).norm() < 1e-12);
    }
}
