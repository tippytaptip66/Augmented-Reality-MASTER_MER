use crate::{GrayImageF32, sobel_gradients};
use ar_camera::{
    CameraIntrinsics, estimate_fundamental_8pt, estimate_homography_dlt, sampson_distance_sq,
};
use ar_core::{ArError, ArResult};
use ar_math::{
    LevenbergMarquardt, LmConfig, NonlinearLeastSquares, RobustKernel, Se3, So3, dlt_nullspace,
    project_to_so3,
};
use glam::{Vec2, Vec3};
use nalgebra as na;
use serde::{Deserialize, Serialize};

fn sample_unique_indices(rng_state: &mut u64, n: usize, k: usize) -> Vec<usize> {
    let k = k.min(n);
    let mut picked = Vec::with_capacity(k);
    let mut attempts = 0;
    while picked.len() < k && attempts < k * 16 + 32 {
        attempts += 1;
        *rng_state = rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let idx = (z as usize) % n;
        if !picked.contains(&idx) {
            picked.push(idx);
        }
    }
    if picked.len() < k {
        for idx in 0..n {
            if !picked.contains(&idx) {
                picked.push(idx);
                if picked.len() == k {
                    break;
                }
            }
        }
    }
    picked
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RansacModelResult {
    pub matrix: [[f64; 3]; 3],
    pub inliers: Vec<usize>,
    pub iterations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PnpResult {
    pub pose: Se3,
    pub inliers: Vec<usize>,
    pub mean_reproj_error_px: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct OpticalFlowPoint {
    pub pt: Vec2,
    pub found: bool,
    pub error: f32,
}

pub fn ransac_fundamental(
    pts1: &[Vec2],
    pts2: &[Vec2],
    max_iters: usize,
    sampson_thresh_px: f64,
) -> ArResult<RansacModelResult> {
    let n = pts1.len();
    if n < 8 || pts2.len() != n {
        return Err(ArError::Validation(
            "RANSAC F requires >= 8 correspondences".to_string(),
        ));
    }
    let thresh_sq = sampson_thresh_px * sampson_thresh_px;
    let mut rng_state = 42_u64;
    let mut best_inliers = Vec::new();
    let mut best_f = na::Matrix3::<f64>::zeros();
    let mut adaptive_iters = max_iters;
    let mut iter = 0;

    while iter < adaptive_iters && iter < max_iters {
        iter += 1;
        let sample = sample_unique_indices(&mut rng_state, n, 8);
        let s1: Vec<Vec2> = sample.iter().map(|&i| pts1[i]).collect();
        let s2: Vec<Vec2> = sample.iter().map(|&i| pts2[i]).collect();
        let Ok(f) = estimate_fundamental_8pt(&s1, &s2) else {
            continue;
        };
        let mut inliers = Vec::new();
        for i in 0..n {
            if sampson_distance_sq(&f, pts1[i], pts2[i]) <= thresh_sq {
                inliers.push(i);
            }
        }
        if inliers.len() > best_inliers.len() {
            best_inliers = inliers;
            best_f = f;
            let w = (best_inliers.len() as f64 / n as f64).clamp(0.05, 0.999);
            let denom = (1.0 - w.powi(8)).max(1e-12);
            let est = ((1.0_f64 - 0.99).ln() / denom.ln()).ceil() as usize;
            adaptive_iters = adaptive_iters.min(est.max(20));
        }
    }

    if best_inliers.len() < 8 {
        return Err(ArError::NumericalDegeneracy(
            "RANSAC Fundamental failed to find sufficient inliers".to_string(),
        ));
    }
    let in1: Vec<Vec2> = best_inliers.iter().map(|&i| pts1[i]).collect();
    let in2: Vec<Vec2> = best_inliers.iter().map(|&i| pts2[i]).collect();
    if let Ok(refined) = estimate_fundamental_8pt(&in1, &in2) {
        best_f = refined;
    }

    Ok(RansacModelResult {
        matrix: matrix3_to_array(&best_f),
        inliers: best_inliers,
        iterations: iter,
    })
}

pub fn ransac_homography(
    pts1: &[Vec2],
    pts2: &[Vec2],
    max_iters: usize,
    reproj_thresh_px: f64,
) -> ArResult<RansacModelResult> {
    let n = pts1.len();
    if n < 4 || pts2.len() != n {
        return Err(ArError::Validation(
            "RANSAC H requires >= 4 correspondences".to_string(),
        ));
    }
    let thresh_sq = reproj_thresh_px * reproj_thresh_px;
    let mut rng_state = 1337_u64;
    let mut best_inliers = Vec::new();
    let mut best_h = na::Matrix3::<f64>::identity();

    for _ in 0..max_iters {
        let sample = sample_unique_indices(&mut rng_state, n, 4);
        let s1: Vec<Vec2> = sample.iter().map(|&i| pts1[i]).collect();
        let s2: Vec<Vec2> = sample.iter().map(|&i| pts2[i]).collect();
        let Ok(h) = estimate_homography_dlt(&s1, &s2) else {
            continue;
        };
        let mut inliers = Vec::new();
        for i in 0..n {
            let p = h * na::Vector3::new(pts1[i].x as f64, pts1[i].y as f64, 1.0);
            if p[2].abs() < 1e-8 {
                continue;
            }
            let dx = p[0] / p[2] - pts2[i].x as f64;
            let dy = p[1] / p[2] - pts2[i].y as f64;
            if dx * dx + dy * dy <= thresh_sq {
                inliers.push(i);
            }
        }
        if inliers.len() > best_inliers.len() {
            best_inliers = inliers;
            best_h = h;
        }
    }

    if best_inliers.len() < 4 {
        return Err(ArError::NumericalDegeneracy(
            "RANSAC Homography failed".to_string(),
        ));
    }
    let in1: Vec<Vec2> = best_inliers.iter().map(|&i| pts1[i]).collect();
    let in2: Vec<Vec2> = best_inliers.iter().map(|&i| pts2[i]).collect();
    if let Ok(refined) = estimate_homography_dlt(&in1, &in2) {
        best_h = refined;
    }
    Ok(RansacModelResult {
        matrix: matrix3_to_array(&best_h),
        inliers: best_inliers,
        iterations: max_iters,
    })
}

/// DLT PnP initialization followed by Levenberg-Marquardt reprojection error refinement over se(3) + t.
pub fn solve_pnp_ransac(
    pts3d: &[Vec3],
    pts2d: &[Vec2],
    cam: &CameraIntrinsics,
    reproj_thresh_px: f64,
    max_iters: usize,
) -> ArResult<PnpResult> {
    let n = pts3d.len();
    if n < 6 || pts2d.len() != n {
        return Err(ArError::Validation(
            "PnP DLT requires >= 6 3D-2D correspondences".to_string(),
        ));
    }

    let mut rng_state = 99_u64;
    let thresh_sq = reproj_thresh_px * reproj_thresh_px;
    let mut best_inliers = Vec::new();
    let mut best_pose = Se3::identity();

    for _ in 0..max_iters.max(1) {
        let sample = sample_unique_indices(&mut rng_state, n, 6);
        let s3: Vec<Vec3> = sample.iter().map(|&i| pts3d[i]).collect();
        let s2: Vec<Vec2> = sample.iter().map(|&i| pts2d[i]).collect();
        let Ok(pose) = solve_pnp_dlt(&s3, &s2, cam) else {
            continue;
        };
        let mut inliers = Vec::new();
        for i in 0..n {
            if let Some(proj) = cam.project_cv(pose.transform_point(pts3d[i])) {
                let err_sq = (proj - pts2d[i]).length_squared() as f64;
                if err_sq <= thresh_sq {
                    inliers.push(i);
                }
            }
        }
        if inliers.len() > best_inliers.len() {
            best_inliers = inliers;
            best_pose = pose;
        }
    }

    if best_inliers.len() < 4 {
        best_pose = solve_pnp_dlt(pts3d, pts2d, cam)?;
        best_inliers = (0..n).collect();
    }

    // Refine with LM on inliers
    let in3: Vec<Vec3> = best_inliers.iter().map(|&i| pts3d[i]).collect();
    let in2: Vec<Vec2> = best_inliers.iter().map(|&i| pts2d[i]).collect();
    let refined = refine_pnp_lm(&in3, &in2, cam, best_pose).unwrap_or(best_pose);

    let err_sum: f64 = best_inliers
        .iter()
        .filter_map(|&i| {
            cam.project_cv(refined.transform_point(pts3d[i]))
                .map(|p| (p - pts2d[i]).length() as f64)
        })
        .sum();
    let mean_err = err_sum / best_inliers.len().max(1) as f64;

    Ok(PnpResult {
        pose: refined,
        inliers: best_inliers,
        mean_reproj_error_px: mean_err,
    })
}

fn solve_pnp_dlt(pts3d: &[Vec3], pts2d: &[Vec2], cam: &CameraIntrinsics) -> ArResult<Se3> {
    let mut a = na::DMatrix::zeros(pts3d.len() * 2, 12);
    for (i, (&xw, &uv)) in pts3d.iter().zip(pts2d.iter()).enumerate() {
        let ray = cam.unproject_pixel(uv.x as f64, uv.y as f64);
        let (x, y) = (ray.x as f64, ray.y as f64);
        let (wx, wy, wz) = (xw.x as f64, xw.y as f64, xw.z as f64);
        a[(i * 2, 0)] = wx;
        a[(i * 2, 1)] = wy;
        a[(i * 2, 2)] = wz;
        a[(i * 2, 3)] = 1.0;
        a[(i * 2, 8)] = -x * wx;
        a[(i * 2, 9)] = -x * wy;
        a[(i * 2, 10)] = -x * wz;
        a[(i * 2, 11)] = -x;

        a[(i * 2 + 1, 4)] = wx;
        a[(i * 2 + 1, 5)] = wy;
        a[(i * 2 + 1, 6)] = wz;
        a[(i * 2 + 1, 7)] = 1.0;
        a[(i * 2 + 1, 8)] = -y * wx;
        a[(i * 2 + 1, 9)] = -y * wy;
        a[(i * 2 + 1, 10)] = -y * wz;
        a[(i * 2 + 1, 11)] = -y;
    }

    let v = dlt_nullspace(&a)?;
    let mut r_raw = na::Matrix3::new(v[0], v[1], v[2], v[4], v[5], v[6], v[8], v[9], v[10]);
    let mut t_raw = na::Vector3::new(v[3], v[7], v[11]);

    // Check sign using average Z of transformed points
    let avg_z: f64 = pts3d
        .iter()
        .map(|p| {
            let vp = na::Vector3::new(p.x as f64, p.y as f64, p.z as f64);
            (r_raw * vp + t_raw)[2]
        })
        .sum::<f64>()
        / pts3d.len() as f64;
    if avg_z < 0.0 {
        r_raw = -r_raw;
        t_raw = -t_raw;
    }

    let r_so3 = project_to_so3(&r_raw)?;
    let scale = (r_raw.norm() / r_so3.norm()).max(1e-8);
    let t = t_raw / scale;
    Ok(Se3::from_rt_na(&r_so3, &t))
}

struct PnpLmProblem<'a> {
    pts3d: &'a [Vec3],
    pts2d: &'a [Vec2],
    cam: &'a CameraIntrinsics,
    base: Se3,
}

impl NonlinearLeastSquares for PnpLmProblem<'_> {
    fn residual_and_jacobian(
        &self,
        delta: &na::DVector<f64>,
    ) -> ArResult<(na::DVector<f64>, na::DMatrix<f64>)> {
        let eval_r = |d: &na::DVector<f64>| -> na::DVector<f64> {
            let dr = So3::exp(Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32));
            let dt = Vec3::new(d[3] as f32, d[4] as f32, d[5] as f32);
            let pose = Se3::new(
                dr.compose(self.base.rotation),
                dr.rotate_point(self.base.translation) + dt,
            );
            let mut r = na::DVector::zeros(self.pts3d.len() * 2);
            for (i, (&pw, &uv)) in self.pts3d.iter().zip(self.pts2d.iter()).enumerate() {
                if let Some(proj) = self.cam.project_cv(pose.transform_point(pw)) {
                    r[i * 2] = (proj.x - uv.x) as f64;
                    r[i * 2 + 1] = (proj.y - uv.y) as f64;
                } else {
                    r[i * 2] = 500.0;
                    r[i * 2 + 1] = 500.0;
                }
            }
            r
        };
        let r0 = eval_r(delta);
        let j = ar_math::numerical_jacobian(eval_r, delta, 1e-5);
        Ok((r0, j))
    }
}

fn refine_pnp_lm(
    pts3d: &[Vec3],
    pts2d: &[Vec2],
    cam: &CameraIntrinsics,
    init: Se3,
) -> ArResult<Se3> {
    let prob = PnpLmProblem {
        pts3d,
        pts2d,
        cam,
        base: init,
    };
    let sol = LevenbergMarquardt::solve(
        &prob,
        na::DVector::zeros(6),
        &LmConfig {
            max_iters: 15,
            kernel: RobustKernel::Huber(2.5),
            ..Default::default()
        },
    )?;
    let d = sol.params;
    let dr = So3::exp(Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32));
    let dt = Vec3::new(d[3] as f32, d[4] as f32, d[5] as f32);
    Ok(Se3::new(
        dr.compose(init.rotation),
        dr.rotate_point(init.translation) + dt,
    ))
}

/// Pyramidal Lucas-Kanade sparse optical flow tracker.
pub fn lucas_kanade_flow(
    prev: &GrayImageF32,
    next: &GrayImageF32,
    prev_pts: &[Vec2],
    win_radius: i32,
    levels: usize,
) -> Vec<OpticalFlowPoint> {
    let levels = levels.clamp(1, 4);
    let mut pyr_a = vec![prev.clone()];
    let mut pyr_b = vec![next.clone()];
    for _ in 1..levels {
        pyr_a.push(pyr_a.last().unwrap().downsample_half());
        pyr_b.push(pyr_b.last().unwrap().downsample_half());
    }
    let grads_a: Vec<(Vec<f32>, Vec<f32>)> = pyr_a.iter().map(sobel_gradients).collect();

    prev_pts
        .iter()
        .map(|&pt0| {
            let mut flow = Vec2::ZERO;
            let mut valid = true;
            let mut final_err = 0.0_f32;
            for lvl in (0..levels).rev() {
                let scale = 1.0 / (1_u32 << lvl) as f32;
                let p_lvl = pt0 * scale;
                flow *= 2.0;
                if lvl == levels - 1 {
                    flow = Vec2::ZERO;
                }
                let ia = &pyr_a[lvl];
                let ib = &pyr_b[lvl];
                let (gx, gy) = &grads_a[lvl];
                let w = ia.width as i32;
                let h = ia.height as i32;

                // Build structure tensor around p_lvl
                let mut gxx = 0.0_f32;
                let mut gxy = 0.0_f32;
                let mut gyy = 0.0_f32;
                for dy in -win_radius..=win_radius {
                    for dx in -win_radius..=win_radius {
                        let px = (p_lvl.x.round() as i32 + dx).clamp(0, w - 1);
                        let py = (p_lvl.y.round() as i32 + dy).clamp(0, h - 1);
                        let idx = (py * w + px) as usize;
                        gxx += gx[idx] * gx[idx];
                        gxy += gx[idx] * gy[idx];
                        gyy += gy[idx] * gy[idx];
                    }
                }
                let det = gxx * gyy - gxy * gxy;
                let trace = gxx + gyy;
                let disc = ((gxx - gyy).powi(2) + 4.0 * gxy * gxy).sqrt();
                let min_eig = 0.5 * (trace - disc);
                if det.abs() < 1e-7 || min_eig < 1e-4 {
                    valid = false;
                    break;
                }

                for _ in 0..8 {
                    let mut bx = 0.0_f32;
                    let mut by = 0.0_f32;
                    let mut err_sum = 0.0_f32;
                    let mut cnt = 0.0_f32;
                    for dy in -win_radius..=win_radius {
                        for dx in -win_radius..=win_radius {
                            let ax = p_lvl.x + dx as f32;
                            let ay = p_lvl.y + dy as f32;
                            let nx = ax + flow.x;
                            let ny = ay + flow.y;
                            if nx < 0.0 || ny < 0.0 || nx >= w as f32 - 1.0 || ny >= h as f32 - 1.0
                            {
                                continue;
                            }
                            let it = ib.sample_bilinear(nx, ny) - ia.sample_bilinear(ax, ay);
                            let px = (ax.round() as i32).clamp(0, w - 1);
                            let py = (ay.round() as i32).clamp(0, h - 1);
                            let idx = (py * w + px) as usize;
                            bx += gx[idx] * it;
                            by += gy[idx] * it;
                            err_sum += it.abs();
                            cnt += 1.0;
                        }
                    }
                    if cnt < 4.0 {
                        valid = false;
                        break;
                    }
                    let dvx = -(gyy * bx - gxy * by) / det;
                    let dvy = -(-gxy * bx + gxx * by) / det;
                    flow += Vec2::new(dvx, dvy);
                    final_err = err_sum / cnt;
                    if dvx * dvx + dvy * dvy < 1e-4 {
                        break;
                    }
                }
            }
            let out_pt = pt0 + flow;
            let in_bounds = out_pt.x >= 0.0
                && out_pt.y >= 0.0
                && out_pt.x < prev.width as f32
                && out_pt.y < prev.height as f32;
            OpticalFlowPoint {
                pt: out_pt,
                found: valid && in_bounds && final_err < 0.15,
                error: final_err,
            }
        })
        .collect()
}

fn matrix3_to_array(m: &na::Matrix3<f64>) -> [[f64; 3]; 3] {
    [
        [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
        [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
        [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{extract_orb, match_orb_ratio};

    #[test]
    fn orb_extract_match_and_pnp_recover_pose() {
        // Textured synthetic checkerboard + gradients
        let mut data = vec![0.0_f32; 160 * 120];
        for y in 0..120 {
            for x in 0..160 {
                let c = (((x / 12) + (y / 12)) % 2) as f32 * 0.7;
                let grad = ((x as f32 * 0.15).sin() * (y as f32 * 0.13).cos()) * 0.25 + 0.25;
                data[y * 160 + x] = (c * 0.7 + grad * 0.3).clamp(0.0, 1.0);
            }
        }
        let img = GrayImageF32 {
            width: 160,
            height: 120,
            data,
        };
        let kps = extract_orb(&img, 200);
        assert!(!kps.is_empty());
        let matches = match_orb_ratio(&kps, &kps, 0.8, 32);
        assert!(!matches.is_empty());

        let cam = CameraIntrinsics::from_fov(640, 480, 60.0);
        let true_pose = Se3::new(
            So3::exp(Vec3::new(0.05, -0.1, 0.03)),
            Vec3::new(0.2, -0.1, 0.5),
        );
        let pts3d = vec![
            Vec3::new(-0.8, -0.5, 3.0),
            Vec3::new(0.9, -0.4, 3.2),
            Vec3::new(-0.6, 0.6, 2.7),
            Vec3::new(0.7, 0.5, 3.5),
            Vec3::new(0.1, -0.7, 3.8),
            Vec3::new(-0.4, 0.1, 2.4),
            Vec3::new(0.5, 0.2, 3.1),
            Vec3::new(-0.2, -0.2, 4.0),
        ];
        let pts2d: Vec<Vec2> = pts3d
            .iter()
            .map(|&p| cam.project_cv(true_pose.transform_point(p)).unwrap())
            .collect();
        let res = solve_pnp_ransac(&pts3d, &pts2d, &cam, 2.5, 25).unwrap();
        assert!(res.mean_reproj_error_px < 1.0);
        assert!((res.pose.translation - true_pose.translation).length() < 0.05);
    }
}
