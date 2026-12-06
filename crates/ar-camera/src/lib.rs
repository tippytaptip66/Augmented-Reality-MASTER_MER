use ar_core::{ArError, ArResult};
use ar_math::{Se3, dlt_nullspace, project_to_so3, svd_decompose};
use glam::{Vec2, Vec3};
use nalgebra as na;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CameraIntrinsics {
    pub width: u32,
    pub height: u32,
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    pub k1: f64,
    pub k2: f64,
    pub k3: f64,
    pub p1: f64,
    pub p2: f64,
}

impl CameraIntrinsics {
    pub fn from_fov(width: u32, height: u32, vertical_fov_deg: f64) -> Self {
        let fy = (height as f64 * 0.5) / (vertical_fov_deg.to_radians() * 0.5).tan().max(1e-6);
        Self {
            width,
            height,
            fx: fy,
            fy,
            cx: width as f64 * 0.5,
            cy: height as f64 * 0.5,
            k1: 0.0,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
        }
    }

    pub fn k_matrix(&self) -> na::Matrix3<f64> {
        na::Matrix3::new(self.fx, 0.0, self.cx, 0.0, self.fy, self.cy, 0.0, 0.0, 1.0)
    }

    pub fn k_inv(&self) -> na::Matrix3<f64> {
        na::Matrix3::new(
            1.0 / self.fx,
            0.0,
            -self.cx / self.fx,
            0.0,
            1.0 / self.fy,
            -self.cy / self.fy,
            0.0,
            0.0,
            1.0,
        )
    }

    /// Project a 3D point in camera coordinates (X right, Y down, Z forward) to pixel coordinates.
    pub fn project_cv(&self, p_cam: Vec3) -> Option<Vec2> {
        if p_cam.z <= 1e-5 {
            return None;
        }
        let x = p_cam.x as f64 / p_cam.z as f64;
        let y = p_cam.y as f64 / p_cam.z as f64;
        let (xd, yd) = self.distort_normalized(x, y);
        Some(Vec2::new(
            (self.fx * xd + self.cx) as f32,
            (self.fy * yd + self.cy) as f32,
        ))
    }

    pub fn distort_normalized(&self, x: f64, y: f64) -> (f64, f64) {
        let r2 = x * x + y * y;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = 1.0 + self.k1 * r2 + self.k2 * r4 + self.k3 * r6;
        let xd = x * radial + 2.0 * self.p1 * x * y + self.p2 * (r2 + 2.0 * x * x);
        let yd = y * radial + self.p1 * (r2 + 2.0 * y * y) + 2.0 * self.p2 * x * y;
        (xd, yd)
    }

    /// Newton-Raphson iterative undistortion of pixel (u, v) to normalized camera ray (x, y, 1).
    pub fn unproject_pixel(&self, u: f64, v: f64) -> Vec3 {
        let xd = (u - self.cx) / self.fx;
        let yd = (v - self.cy) / self.fy;
        let mut x = xd;
        let mut y = yd;
        if self.k1.abs() > 1e-12
            || self.k2.abs() > 1e-12
            || self.p1.abs() > 1e-12
            || self.p2.abs() > 1e-12
        {
            for _ in 0..8 {
                let r2 = x * x + y * y;
                let r4 = r2 * r2;
                let r6 = r4 * r2;
                let radial = (1.0 + self.k1 * r2 + self.k2 * r4 + self.k3 * r6).max(1e-4);
                let dx = 2.0 * self.p1 * x * y + self.p2 * (r2 + 2.0 * x * x);
                let dy = self.p1 * (r2 + 2.0 * y * y) + 2.0 * self.p2 * x * y;
                x = (xd - dx) / radial;
                y = (yd - dy) / radial;
            }
        }
        Vec3::new(x as f32, y as f32, 1.0)
    }
}

/// Hartley isotropic point normalization returning (normalized_pts, 3x3 similarity transform T).
pub fn normalize_points_2d(pts: &[Vec2]) -> ArResult<(Vec<Vec2>, na::Matrix3<f64>)> {
    if pts.is_empty() {
        return Err(ArError::Validation(
            "cannot normalize empty point list".to_string(),
        ));
    }
    let n = pts.len() as f64;
    let mean_x = pts.iter().map(|p| p.x as f64).sum::<f64>() / n;
    let mean_y = pts.iter().map(|p| p.y as f64).sum::<f64>() / n;
    let mean_dist = pts
        .iter()
        .map(|p| ((p.x as f64 - mean_x).powi(2) + (p.y as f64 - mean_y).powi(2)).sqrt())
        .sum::<f64>()
        / n;
    if mean_dist < 1e-9 {
        return Err(ArError::NumericalDegeneracy(
            "degenerate point configuration with zero spread".to_string(),
        ));
    }
    let scale = std::f64::consts::SQRT_2 / mean_dist;
    let t = na::Matrix3::new(
        scale,
        0.0,
        -scale * mean_x,
        0.0,
        scale,
        -scale * mean_y,
        0.0,
        0.0,
        1.0,
    );
    let norm = pts
        .iter()
        .map(|p| {
            Vec2::new(
                ((p.x as f64 - mean_x) * scale) as f32,
                ((p.y as f64 - mean_y) * scale) as f32,
            )
        })
        .collect();
    Ok((norm, t))
}

/// Normalized 8-point Fundamental matrix estimation with rank-2 enforcement.
pub fn estimate_fundamental_8pt(pts1: &[Vec2], pts2: &[Vec2]) -> ArResult<na::Matrix3<f64>> {
    if pts1.len() < 8 || pts1.len() != pts2.len() {
        return Err(ArError::Validation(
            "8-point algorithm requires >= 8 point pairs".to_string(),
        ));
    }
    let (n1, t1) = normalize_points_2d(pts1)?;
    let (n2, t2) = normalize_points_2d(pts2)?;

    let m = pts1.len();
    let mut a = na::DMatrix::zeros(m, 9);
    for i in 0..m {
        let (x1, y1) = (n1[i].x as f64, n1[i].y as f64);
        let (x2, y2) = (n2[i].x as f64, n2[i].y as f64);
        a[(i, 0)] = x2 * x1;
        a[(i, 1)] = x2 * y1;
        a[(i, 2)] = x2;
        a[(i, 3)] = y2 * x1;
        a[(i, 4)] = y2 * y1;
        a[(i, 5)] = y2;
        a[(i, 6)] = x1;
        a[(i, 7)] = y1;
        a[(i, 8)] = 1.0;
    }

    let f_vec = dlt_nullspace(&a)?;
    let f_raw = na::Matrix3::new(
        f_vec[0], f_vec[1], f_vec[2], f_vec[3], f_vec[4], f_vec[5], f_vec[6], f_vec[7], f_vec[8],
    );
    // Enforce rank 2
    let svd = svd_decompose(&na::DMatrix::from_iterator(3, 3, f_raw.iter().copied()))?;
    let mut d = na::Matrix3::zeros();
    d[(0, 0)] = svd.singular_values[0];
    d[(1, 1)] = svd.singular_values[1];
    let u = na::Matrix3::from_iterator(svd.u.iter().copied());
    let vt = na::Matrix3::from_iterator(svd.vt.iter().copied());
    let f_rank2 = u * d * vt;
    Ok(t2.transpose() * f_rank2 * t1)
}

/// Sampson epipolar error squared for a point pair (p1, p2) under Fundamental matrix F.
pub fn sampson_distance_sq(f: &na::Matrix3<f64>, p1: Vec2, p2: Vec2) -> f64 {
    let x1 = na::Vector3::new(p1.x as f64, p1.y as f64, 1.0);
    let x2 = na::Vector3::new(p2.x as f64, p2.y as f64, 1.0);
    let fx1 = f * x1;
    let ftx2 = f.transpose() * x2;
    let num = x2.dot(&fx1);
    let denom = fx1[0] * fx1[0] + fx1[1] * fx1[1] + ftx2[0] * ftx2[0] + ftx2[1] * ftx2[1];
    if denom < 1e-12 {
        f64::INFINITY
    } else {
        (num * num) / denom
    }
}

/// Estimate planar 2D homography H (x2 ~ H x1) via normalized DLT.
pub fn estimate_homography_dlt(pts1: &[Vec2], pts2: &[Vec2]) -> ArResult<na::Matrix3<f64>> {
    if pts1.len() < 4 || pts1.len() != pts2.len() {
        return Err(ArError::Validation(
            "homography requires >= 4 point pairs".to_string(),
        ));
    }
    let (n1, t1) = normalize_points_2d(pts1)?;
    let (n2, t2) = normalize_points_2d(pts2)?;
    let mut a = na::DMatrix::zeros(pts1.len() * 2, 9);
    for i in 0..pts1.len() {
        let (x, y) = (n1[i].x as f64, n1[i].y as f64);
        let (u, v) = (n2[i].x as f64, n2[i].y as f64);
        a[(i * 2, 0)] = -x;
        a[(i * 2, 1)] = -y;
        a[(i * 2, 2)] = -1.0;
        a[(i * 2, 6)] = u * x;
        a[(i * 2, 7)] = u * y;
        a[(i * 2, 8)] = u;

        a[(i * 2 + 1, 3)] = -x;
        a[(i * 2 + 1, 4)] = -y;
        a[(i * 2 + 1, 5)] = -1.0;
        a[(i * 2 + 1, 6)] = v * x;
        a[(i * 2 + 1, 7)] = v * y;
        a[(i * 2 + 1, 8)] = v;
    }
    let h_vec = dlt_nullspace(&a)?;
    let h_norm = na::Matrix3::new(
        h_vec[0], h_vec[1], h_vec[2], h_vec[3], h_vec[4], h_vec[5], h_vec[6], h_vec[7], h_vec[8],
    );
    let t2_inv = t2
        .try_inverse()
        .ok_or_else(|| ArError::NumericalDegeneracy("singular normalization T2".to_string()))?;
    Ok(t2_inv * h_norm * t1)
}

pub fn essential_from_fundamental(
    f: &na::Matrix3<f64>,
    k1: &CameraIntrinsics,
    k2: &CameraIntrinsics,
) -> ArResult<na::Matrix3<f64>> {
    let e_raw = k2.k_matrix().transpose() * f * k1.k_matrix();
    let svd = e_raw.svd(true, true);
    let u = svd
        .u
        .ok_or_else(|| ArError::NumericalDegeneracy("E SVD U missing".to_string()))?;
    let vt = svd
        .v_t
        .ok_or_else(|| ArError::NumericalDegeneracy("E SVD Vt missing".to_string()))?;
    let s = 0.5 * (svd.singular_values[0] + svd.singular_values[1]);
    let diag = na::Matrix3::from_diagonal(&na::Vector3::new(s, s, 0.0));
    Ok(u * diag * vt)
}

/// Decompose Essential matrix E into 4 candidate (R, t) poses and pick the one satisfying chirality.
pub fn recover_pose_from_essential(
    e: &na::Matrix3<f64>,
    k1: &CameraIntrinsics,
    k2: &CameraIntrinsics,
    pts1: &[Vec2],
    pts2: &[Vec2],
) -> ArResult<(Se3, Vec<Vec3>)> {
    let svd = e.svd(true, true);
    let mut u = svd
        .u
        .ok_or_else(|| ArError::NumericalDegeneracy("E decompose U missing".to_string()))?;
    let mut vt = svd
        .v_t
        .ok_or_else(|| ArError::NumericalDegeneracy("E decompose Vt missing".to_string()))?;
    if u.determinant() < 0.0 {
        u.set_column(2, &(-u.column(2)));
    }
    if vt.determinant() < 0.0 {
        vt.set_row(2, &(-vt.row(2)));
    }

    let w = na::Matrix3::new(0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    let r1 = project_to_so3(&(u * w * vt))?;
    let r2 = project_to_so3(&(u * w.transpose() * vt))?;
    let t = u.column(2).into_owned();

    let candidates = [(r1, t), (r1, -t), (r2, t), (r2, -t)];

    let p1 = na::Matrix3x4::new(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0);
    let mut best_inliers = 0_usize;
    let mut best_pose = Se3::identity();
    let mut best_pts = Vec::new();

    for (r, tr) in candidates {
        let mut p2 = na::Matrix3x4::zeros();
        p2.fixed_view_mut::<3, 3>(0, 0).copy_from(&r);
        p2.column_mut(3).copy_from(&tr);

        let mut good_pts = Vec::with_capacity(pts1.len());
        let mut positive_count = 0_usize;
        for (uv1, uv2) in pts1.iter().zip(pts2.iter()) {
            let ray1 = k1.unproject_pixel(uv1.x as f64, uv1.y as f64);
            let ray2 = k2.unproject_pixel(uv2.x as f64, uv2.y as f64);
            if let Ok(x3d) = triangulate_dlt_normalized(&p1, &p2, ray1, ray2) {
                let x_na = na::Vector3::new(x3d.x as f64, x3d.y as f64, x3d.z as f64);
                let x_c2 = r * x_na + tr;
                if x3d.z > 0.05 && x_c2[2] > 0.05 && x3d.length() < 500.0 {
                    positive_count += 1;
                    good_pts.push(x3d);
                }
            }
        }
        if positive_count > best_inliers {
            best_inliers = positive_count;
            best_pose = Se3::from_rt_na(&r, &tr);
            best_pts = good_pts;
        }
    }

    if best_inliers == 0 {
        return Err(ArError::NumericalDegeneracy(
            "no valid positive-depth triangulation from Essential matrix".to_string(),
        ));
    }
    Ok((best_pose, best_pts))
}

/// Linear DLT triangulation from two normalized projection matrices P1, P2 and normalized image rays.
pub fn triangulate_dlt_normalized(
    p1: &na::Matrix3x4<f64>,
    p2: &na::Matrix3x4<f64>,
    ray1: Vec3,
    ray2: Vec3,
) -> ArResult<Vec3> {
    let mut a = na::Matrix4::<f64>::zeros();
    let x1 = ray1.x as f64;
    let y1 = ray1.y as f64;
    let x2 = ray2.x as f64;
    let y2 = ray2.y as f64;
    a.row_mut(0).copy_from(&(x1 * p1.row(2) - p1.row(0)));
    a.row_mut(1).copy_from(&(y1 * p1.row(2) - p1.row(1)));
    a.row_mut(2).copy_from(&(x2 * p2.row(2) - p2.row(0)));
    a.row_mut(3).copy_from(&(y2 * p2.row(2) - p2.row(1)));

    let svd = a.svd(false, true);
    let vt = svd
        .v_t
        .ok_or_else(|| ArError::NumericalDegeneracy("triangulate SVD failed".to_string()))?;
    let x = vt.row(3);
    if x[3].abs() < 1e-10 {
        return Err(ArError::NumericalDegeneracy(
            "point at infinity".to_string(),
        ));
    }
    Ok(Vec3::new(
        (x[0] / x[3]) as f32,
        (x[1] / x[3]) as f32,
        (x[2] / x[3]) as f32,
    ))
}

/// Compute camera-to-world projection matrix P = K [R | t] from Se3 world-to-camera pose.
pub fn projection_matrix_3x4(k: &CameraIntrinsics, world_to_cam: &Se3) -> na::Matrix3x4<f64> {
    let r = world_to_cam.rotation.to_na_matrix3();
    let t = na::Vector3::new(
        world_to_cam.translation.x as f64,
        world_to_cam.translation.y as f64,
        world_to_cam.translation.z as f64,
    );
    let mut rt = na::Matrix3x4::zeros();
    rt.fixed_view_mut::<3, 3>(0, 0).copy_from(&r);
    rt.column_mut(3).copy_from(&t);
    k.k_matrix() * rt
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_math::So3;

    #[test]
    fn distortion_undistort_and_essential_pose_recovery() {
        let mut cam = CameraIntrinsics::from_fov(640, 480, 60.0);
        cam.k1 = -0.15;
        cam.k2 = 0.04;
        let p = Vec3::new(0.4, -0.25, 2.5);
        let px = cam.project_cv(p).unwrap();
        let ray = cam.unproject_pixel(px.x as f64, px.y as f64);
        assert!((ray.x - p.x / p.z).abs() < 1e-4);
        assert!((ray.y - p.y / p.z).abs() < 1e-4);

        // Synthetic 2-view Essential matrix recovery
        let true_pose = Se3::new(
            So3::exp(Vec3::new(0.02, -0.15, 0.01)),
            Vec3::new(0.4, 0.05, 0.1),
        );
        let pts_world = vec![
            Vec3::new(-0.8, -0.6, 3.0),
            Vec3::new(0.7, -0.5, 3.4),
            Vec3::new(-0.5, 0.7, 2.8),
            Vec3::new(0.9, 0.6, 3.6),
            Vec3::new(0.1, -0.2, 4.1),
            Vec3::new(-0.3, 0.2, 2.5),
            Vec3::new(0.4, 0.3, 3.2),
            Vec3::new(-0.9, 0.1, 3.9),
            Vec3::new(0.2, -0.8, 3.5),
            Vec3::new(-0.1, 0.9, 2.9),
        ];
        let cam0 = CameraIntrinsics::from_fov(640, 480, 60.0);
        let pts1: Vec<Vec2> = pts_world
            .iter()
            .map(|&x| cam0.project_cv(x).unwrap())
            .collect();
        let pts2: Vec<Vec2> = pts_world
            .iter()
            .map(|&x| cam0.project_cv(true_pose.transform_point(x)).unwrap())
            .collect();

        let f = estimate_fundamental_8pt(&pts1, &pts2).unwrap();
        let e = essential_from_fundamental(&f, &cam0, &cam0).unwrap();
        let (rec, tri) = recover_pose_from_essential(&e, &cam0, &cam0, &pts1, &pts2).unwrap();
        assert_eq!(tri.len(), pts_world.len());
        let t_dir_rec = rec.translation.normalize();
        let t_dir_true = true_pose.translation.normalize();
        assert!(t_dir_rec.dot(t_dir_true) > 0.98);
    }
}
