use ar_camera::{
    CameraIntrinsics, essential_from_fundamental, projection_matrix_3x4,
    recover_pose_from_essential, triangulate_dlt_normalized,
};
use ar_core::{ArError, ArResult};
use ar_math::{LevenbergMarquardt, LmConfig, NonlinearLeastSquares, RobustKernel, Se3, So3};
use ar_vision::{
    GrayImageF32, OrbKeypoint, extract_orb, laplacian_blur_score, match_orb_ratio,
    ransac_fundamental, solve_pnp_ransac,
};
use glam::{Vec2, Vec3};
use image::DynamicImage;
use nalgebra as na;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameQualityReport {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    pub blur_score: f64,
    pub mean_luma: f64,
    pub keypoint_count: usize,
    pub accepted: bool,
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InputView {
    pub id: usize,
    pub image: DynamicImage,
    pub gray: GrayImageF32,
    pub intrinsics: CameraIntrinsics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SparsePoint {
    pub position: [f32; 3],
    pub color_rgb: [u8; 3],
    pub track_len: usize,
    pub error_px: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredCamera {
    pub view_id: usize,
    pub intrinsics: CameraIntrinsics,
    pub world_to_cam: Se3,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SfmReconstruction {
    pub cameras: Vec<RegisteredCamera>,
    pub points: Vec<SparsePoint>,
    pub quality_reports: Vec<FrameQualityReport>,
    pub mean_reprojection_error_px: f64,
    pub diagnostics: Vec<String>,
}

/// Evaluate image sharpness, exposure, and feature texture richness before SfM matching.
pub fn assess_image_quality(
    index: usize,
    _img: &DynamicImage,
    gray: &GrayImageF32,
    min_blur_score: f64,
    min_keypoints: usize,
) -> (FrameQualityReport, Vec<OrbKeypoint>) {
    let blur_score = laplacian_blur_score(gray);
    let mean_luma =
        gray.data.iter().map(|&v| v as f64).sum::<f64>() / gray.data.len().max(1) as f64;
    let kps = extract_orb(gray, 800);

    let mut rejection = None;
    if gray.width < 120 || gray.height < 120 {
        rejection = Some("resolution below 120px minimum".to_string());
    } else if blur_score < min_blur_score {
        rejection = Some(format!("image too blurry (laplacian var={blur_score:.6})"));
    } else if mean_luma < 0.06 {
        rejection = Some("image severely underexposed / too dark".to_string());
    } else if mean_luma > 0.96 {
        rejection = Some("image severely overexposed / washed out".to_string());
    } else if kps.len() < min_keypoints {
        rejection = Some(format!(
            "insufficient textured features ({} < {min_keypoints}; blank, reflective, or transparent surface)",
            kps.len()
        ));
    }

    let accepted = rejection.is_none();
    let report = FrameQualityReport {
        index,
        width: gray.width,
        height: gray.height,
        blur_score,
        mean_luma,
        keypoint_count: kps.len(),
        accepted,
        rejection_reason: rejection,
    };
    (report, kps)
}

#[derive(Clone)]
struct VerifiedPair {
    i: usize,
    j: usize,
    matches: Vec<(usize, usize)>,
    median_parallax_px: f32,
}

/// Incremental Structure-from-Motion pipeline implemented natively in Rust.
pub fn run_incremental_sfm(views: &[InputView]) -> ArResult<SfmReconstruction> {
    if views.len() < 2 {
        return Err(ArError::Validation(
            "photogrammetry requires at least 2 overlapping views".to_string(),
        ));
    }

    let mut quality_reports = Vec::with_capacity(views.len());
    let mut view_kps: Vec<Vec<OrbKeypoint>> = Vec::with_capacity(views.len());
    let mut valid_indices = Vec::new();
    for (idx, v) in views.iter().enumerate() {
        let (rep, kps) = assess_image_quality(idx, &v.image, &v.gray, 0.00015, 25);
        if rep.accepted {
            valid_indices.push(idx);
        }
        quality_reports.push(rep);
        view_kps.push(kps);
    }

    if valid_indices.len() < 2 {
        let reasons: Vec<String> = quality_reports
            .iter()
            .filter_map(|r| {
                r.rejection_reason
                    .as_ref()
                    .map(|m| format!("frame {}: {m}", r.index))
            })
            .collect();
        return Err(ArError::NumericalDegeneracy(format!(
            "fewer than 2 usable frames after quality gating: {}",
            reasons.join("; ")
        )));
    }

    // Exhaustive / sliding pair matching + RANSAC F geometric verification
    let mut pairs = Vec::new();
    for a_pos in 0..valid_indices.len() {
        for b_pos in (a_pos + 1)..valid_indices.len() {
            let i = valid_indices[a_pos];
            let j = valid_indices[b_pos];
            let raw = match_orb_ratio(&view_kps[i], &view_kps[j], 0.78, 64);
            if raw.len() < 12 {
                continue;
            }
            let pts1: Vec<Vec2> = raw.iter().map(|m| view_kps[i][m.idx1].pt).collect();
            let pts2: Vec<Vec2> = raw.iter().map(|m| view_kps[j][m.idx2].pt).collect();
            if let Ok(rf) = ransac_fundamental(&pts1, &pts2, 120, 3.0)
                && rf.inliers.len() >= 10
            {
                let verified_matches: Vec<(usize, usize)> = rf
                    .inliers
                    .iter()
                    .map(|&in_idx| (raw[in_idx].idx1, raw[in_idx].idx2))
                    .collect();
                let mut disp: Vec<f32> = verified_matches
                    .iter()
                    .map(|&(k1, k2)| (view_kps[i][k1].pt - view_kps[j][k2].pt).length())
                    .collect();
                disp.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let median_parallax_px = disp[disp.len() / 2];
                pairs.push(VerifiedPair {
                    i,
                    j,
                    matches: verified_matches,
                    median_parallax_px,
                });
            }
        }
    }

    if pairs.is_empty() {
        return Err(ArError::NumericalDegeneracy(
            "insufficient image overlap or repetitive texture: no geometrically verified view pairs found".to_string(),
        ));
    }

    // Select best initialization pair balancing inlier count and baseline parallax
    pairs.sort_by(|a, b| {
        let sa = a.matches.len() as f32 * a.median_parallax_px.min(40.0);
        let sb = b.matches.len() as f32 * b.median_parallax_px.min(40.0);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
    let init_pair = &pairs[0];
    if init_pair.median_parallax_px < 2.0 {
        return Err(ArError::NumericalDegeneracy(
            "insufficient camera baseline / pure rotation detected (< 2px parallax across views)"
                .to_string(),
        ));
    }

    let pts1: Vec<Vec2> = init_pair
        .matches
        .iter()
        .map(|&(k1, _)| view_kps[init_pair.i][k1].pt)
        .collect();
    let pts2: Vec<Vec2> = init_pair
        .matches
        .iter()
        .map(|&(_, k2)| view_kps[init_pair.j][k2].pt)
        .collect();
    let f_init = ar_camera::estimate_fundamental_8pt(&pts1, &pts2)?;
    let e_init = essential_from_fundamental(
        &f_init,
        &views[init_pair.i].intrinsics,
        &views[init_pair.j].intrinsics,
    )?;
    let (pose_j, _pts_local) = recover_pose_from_essential(
        &e_init,
        &views[init_pair.i].intrinsics,
        &views[init_pair.j].intrinsics,
        &pts1,
        &pts2,
    )?;

    let mut poses: BTreeMap<usize, Se3> = BTreeMap::new();
    poses.insert(init_pair.i, Se3::identity());
    poses.insert(init_pair.j, pose_j);

    // Map (view_id, kp_idx) -> point3d_idx
    let mut obs_to_pt: HashMap<(usize, usize), usize> = HashMap::new();
    let mut points3d: Vec<Vec3> = Vec::new();
    let mut point_colors: Vec<[u8; 3]> = Vec::new();
    let mut point_tracks: Vec<Vec<(usize, usize)>> = Vec::new();

    let p_i = projection_matrix_3x4(&CameraIntrinsics::from_fov(1, 1, 90.0), &Se3::identity());
    // Use normalized projection matrices for DLT
    let p_norm_i = normalized_proj(&Se3::identity());
    let p_norm_j = normalized_proj(&pose_j);
    let _ = p_i;

    for &(k1, k2) in &init_pair.matches {
        let uv1 = view_kps[init_pair.i][k1].pt;
        let uv2 = view_kps[init_pair.j][k2].pt;
        let r1 = views[init_pair.i]
            .intrinsics
            .unproject_pixel(uv1.x as f64, uv1.y as f64);
        let r2 = views[init_pair.j]
            .intrinsics
            .unproject_pixel(uv2.x as f64, uv2.y as f64);
        if let Ok(x3) = triangulate_dlt_normalized(&p_norm_i, &p_norm_j, r1, r2)
            && x3.z > 0.05
            && x3.length() < 200.0
        {
            let pid = points3d.len();
            points3d.push(x3);
            point_colors.push(sample_rgb(&views[init_pair.i].image, uv1));
            point_tracks.push(vec![(init_pair.i, k1), (init_pair.j, k2)]);
            obs_to_pt.insert((init_pair.i, k1), pid);
            obs_to_pt.insert((init_pair.j, k2), pid);
        }
    }

    // Incremental PnP registration of remaining views
    let mut diagnostics = Vec::new();
    for _pass in 0..valid_indices.len() {
        let mut best_next: Option<(usize, Vec<Vec3>, Vec<Vec2>, Vec<usize>)> = None;
        for &vid in &valid_indices {
            if poses.contains_key(&vid) {
                continue;
            }
            let mut p3 = Vec::new();
            let mut p2 = Vec::new();
            let mut k_indices = Vec::new();
            for pair in &pairs {
                if pair.i == vid && poses.contains_key(&pair.j) {
                    for &(k_self, k_other) in &pair.matches {
                        if let Some(&pid) = obs_to_pt.get(&(pair.j, k_other)) {
                            p3.push(points3d[pid]);
                            p2.push(view_kps[vid][k_self].pt);
                            k_indices.push(k_self);
                        }
                    }
                } else if pair.j == vid && poses.contains_key(&pair.i) {
                    for &(k_other, k_self) in &pair.matches {
                        if let Some(&pid) = obs_to_pt.get(&(pair.i, k_other)) {
                            p3.push(points3d[pid]);
                            p2.push(view_kps[vid][k_self].pt);
                            k_indices.push(k_self);
                        }
                    }
                }
            }
            if p3.len() >= 6
                && best_next
                    .as_ref()
                    .is_none_or(|(_, bp3, _, _)| p3.len() > bp3.len())
            {
                best_next = Some((vid, p3, p2, k_indices));
            }
        }

        let Some((vid, p3, p2, _)) = best_next else {
            break;
        };
        if let Ok(pnp) = solve_pnp_ransac(&p3, &p2, &views[vid].intrinsics, 4.0, 30) {
            poses.insert(vid, pnp.pose);
            // Triangulate additional points against registered neighbors
            let p_new = normalized_proj(&pnp.pose);
            for pair in &pairs {
                let (other_id, is_self_first) = if pair.i == vid && poses.contains_key(&pair.j) {
                    (pair.j, true)
                } else if pair.j == vid && poses.contains_key(&pair.i) {
                    (pair.i, false)
                } else {
                    continue;
                };
                let p_other = normalized_proj(&poses[&other_id]);
                for &(ka, kb) in &pair.matches {
                    let (k_self, k_other) = if is_self_first { (ka, kb) } else { (kb, ka) };
                    if obs_to_pt.contains_key(&(vid, k_self)) {
                        continue;
                    }
                    if let Some(&pid) = obs_to_pt.get(&(other_id, k_other)) {
                        obs_to_pt.insert((vid, k_self), pid);
                        point_tracks[pid].push((vid, k_self));
                        continue;
                    }
                    let uv_self = view_kps[vid][k_self].pt;
                    let uv_other = view_kps[other_id][k_other].pt;
                    let r_self = views[vid]
                        .intrinsics
                        .unproject_pixel(uv_self.x as f64, uv_self.y as f64);
                    let r_other = views[other_id]
                        .intrinsics
                        .unproject_pixel(uv_other.x as f64, uv_other.y as f64);
                    if let Ok(x3) = triangulate_dlt_normalized(&p_new, &p_other, r_self, r_other)
                        && poses[&vid].transform_point(x3).z > 0.05
                        && x3.length() < 200.0
                    {
                        let pid = points3d.len();
                        points3d.push(x3);
                        point_colors.push(sample_rgb(&views[vid].image, uv_self));
                        point_tracks.push(vec![(vid, k_self), (other_id, k_other)]);
                        obs_to_pt.insert((vid, k_self), pid);
                        obs_to_pt.insert((other_id, k_other), pid);
                    }
                }
            }
        } else {
            diagnostics.push(format!(
                "PnP registration skipped view {vid} due to high residual"
            ));
        }
    }

    // Global Levenberg-Marquardt Bundle Adjustment (if problem size is tractable)
    let reg_view_ids: Vec<usize> = poses.keys().copied().collect();
    if reg_view_ids.len() >= 2 && points3d.len() >= 4 && points3d.len() <= 200 {
        if let Ok((ba_poses, ba_pts)) = run_bundle_adjustment(
            views,
            &view_kps,
            &reg_view_ids,
            &poses,
            &points3d,
            &point_tracks,
        ) {
            poses = ba_poses;
            points3d = ba_pts;
        }
    } else {
        diagnostics.push(
            "Skipped full dense LM BA due to point count; per-view PnP LM applied".to_string(),
        );
    }

    // Compute final reprojection error
    let mut err_sum = 0.0_f64;
    let mut obs_cnt = 0_usize;
    let mut sparse_points = Vec::with_capacity(points3d.len());
    for (pid, &pt) in points3d.iter().enumerate() {
        let mut pt_err = 0.0_f64;
        let mut pt_obs = 0_usize;
        for &(vid, kidx) in &point_tracks[pid] {
            if let Some(pose) = poses.get(&vid)
                && let Some(proj) = views[vid].intrinsics.project_cv(pose.transform_point(pt))
            {
                let e = (proj - view_kps[vid][kidx].pt).length() as f64;
                pt_err += e;
                pt_obs += 1;
            }
        }
        if pt_obs > 0 {
            err_sum += pt_err;
            obs_cnt += pt_obs;
            sparse_points.push(SparsePoint {
                position: pt.to_array(),
                color_rgb: point_colors[pid],
                track_len: pt_obs,
                error_px: pt_err / pt_obs as f64,
            });
        }
    }

    let cameras = reg_view_ids
        .iter()
        .map(|&vid| RegisteredCamera {
            view_id: vid,
            intrinsics: views[vid].intrinsics,
            world_to_cam: poses[&vid],
        })
        .collect();

    Ok(SfmReconstruction {
        cameras,
        points: sparse_points,
        quality_reports,
        mean_reprojection_error_px: err_sum / obs_cnt.max(1) as f64,
        diagnostics,
    })
}

fn normalized_proj(pose: &Se3) -> na::Matrix3x4<f64> {
    let r = pose.rotation.to_na_matrix3();
    let t = na::Vector3::new(
        pose.translation.x as f64,
        pose.translation.y as f64,
        pose.translation.z as f64,
    );
    let mut p = na::Matrix3x4::zeros();
    p.fixed_view_mut::<3, 3>(0, 0).copy_from(&r);
    p.column_mut(3).copy_from(&t);
    p
}

fn sample_rgb(img: &DynamicImage, uv: Vec2) -> [u8; 3] {
    use image::GenericImageView;
    let (w, h) = img.dimensions();
    let x = (uv.x.round() as u32).min(w.saturating_sub(1));
    let y = (uv.y.round() as u32).min(h.saturating_sub(1));
    let p = img.get_pixel(x, y);
    [p[0], p[1], p[2]]
}

struct BundleAdjustmentProblem<'a> {
    views: &'a [InputView],
    view_kps: &'a [Vec<OrbKeypoint>],
    reg_view_ids: &'a [usize],
    view_id_to_slot: HashMap<usize, usize>,
    base_poses: Vec<Se3>,
    base_pts: &'a [Vec3],
    observations: Vec<(usize, usize, Vec2)>, // (slot, pt_idx, uv)
}

impl NonlinearLeastSquares for BundleAdjustmentProblem<'_> {
    fn residual_and_jacobian(
        &self,
        x: &na::DVector<f64>,
    ) -> ArResult<(na::DVector<f64>, na::DMatrix<f64>)> {
        let eval_r = |p: &na::DVector<f64>| -> na::DVector<f64> {
            let n_cams = self.reg_view_ids.len().saturating_sub(1);
            let mut cam_poses = self.base_poses.clone();
            for s in 0..n_cams {
                let off = s * 6;
                let dr = So3::exp(Vec3::new(
                    p[off] as f32,
                    p[off + 1] as f32,
                    p[off + 2] as f32,
                ));
                let dt = Vec3::new(p[off + 3] as f32, p[off + 4] as f32, p[off + 5] as f32);
                let base = self.base_poses[s + 1];
                cam_poses[s + 1] = Se3::new(
                    dr.compose(base.rotation),
                    dr.rotate_point(base.translation) + dt,
                );
            }
            let pt_base_off = n_cams * 6;
            let mut res = na::DVector::zeros(self.observations.len() * 2);
            for (oi, &(slot, pid, uv)) in self.observations.iter().enumerate() {
                let poff = pt_base_off + pid * 3;
                let pt = self.base_pts[pid]
                    + Vec3::new(p[poff] as f32, p[poff + 1] as f32, p[poff + 2] as f32);
                let vid = self.reg_view_ids[slot];
                if let Some(proj) = self.views[vid]
                    .intrinsics
                    .project_cv(cam_poses[slot].transform_point(pt))
                {
                    res[oi * 2] = (proj.x - uv.x) as f64;
                    res[oi * 2 + 1] = (proj.y - uv.y) as f64;
                } else {
                    res[oi * 2] = 100.0;
                    res[oi * 2 + 1] = 100.0;
                }
            }
            res
        };
        let r0 = eval_r(x);
        let j = ar_math::numerical_jacobian(eval_r, x, 1e-5);
        Ok((r0, j))
    }
}

fn run_bundle_adjustment(
    views: &[InputView],
    view_kps: &[Vec<OrbKeypoint>],
    reg_view_ids: &[usize],
    poses: &BTreeMap<usize, Se3>,
    points3d: &[Vec3],
    point_tracks: &[Vec<(usize, usize)>],
) -> ArResult<(BTreeMap<usize, Se3>, Vec<Vec3>)> {
    let mut view_id_to_slot = HashMap::new();
    let mut base_poses = Vec::with_capacity(reg_view_ids.len());
    for (slot, &vid) in reg_view_ids.iter().enumerate() {
        view_id_to_slot.insert(vid, slot);
        base_poses.push(poses[&vid]);
    }
    let mut observations = Vec::new();
    for (pid, track) in point_tracks.iter().enumerate() {
        for &(vid, kidx) in track {
            if let Some(&slot) = view_id_to_slot.get(&vid) {
                observations.push((slot, pid, view_kps[vid][kidx].pt));
            }
        }
    }

    let dim = reg_view_ids.len().saturating_sub(1) * 6 + points3d.len() * 3;
    let prob = BundleAdjustmentProblem {
        views,
        view_kps,
        reg_view_ids,
        view_id_to_slot,
        base_poses: base_poses.clone(),
        base_pts: points3d,
        observations,
    };
    let sol = LevenbergMarquardt::solve(
        &prob,
        na::DVector::zeros(dim),
        &LmConfig {
            max_iters: 10,
            kernel: RobustKernel::Huber(2.0),
            ..Default::default()
        },
    )?;

    let p = sol.params;
    let n_cams = reg_view_ids.len().saturating_sub(1);
    let mut out_poses = BTreeMap::new();
    out_poses.insert(reg_view_ids[0], base_poses[0]);
    for s in 0..n_cams {
        let off = s * 6;
        let dr = So3::exp(Vec3::new(
            p[off] as f32,
            p[off + 1] as f32,
            p[off + 2] as f32,
        ));
        let dt = Vec3::new(p[off + 3] as f32, p[off + 4] as f32, p[off + 5] as f32);
        let base = base_poses[s + 1];
        out_poses.insert(
            reg_view_ids[s + 1],
            Se3::new(
                dr.compose(base.rotation),
                dr.rotate_point(base.translation) + dt,
            ),
        );
    }
    let pt_base_off = n_cams * 6;
    let out_pts = (0..points3d.len())
        .map(|pid| {
            let off = pt_base_off + pid * 3;
            points3d[pid] + Vec3::new(p[off] as f32, p[off + 1] as f32, p[off + 2] as f32)
        })
        .collect();
    Ok((out_poses, out_pts))
}

/// Optional controlled COLMAP adapter executed strictly with direct argument arrays (no shell interpolation).
pub struct ColmapAdapter {
    pub colmap_bin: String,
}

impl ColmapAdapter {
    pub fn is_available(&self) -> bool {
        Command::new(&self.colmap_bin).arg("-h").output().is_ok()
    }

    pub fn run_automatic_reconstructor(
        &self,
        workspace_dir: &Path,
        image_dir: &Path,
    ) -> ArResult<()> {
        if !self.is_available() {
            return Err(ArError::ExternalUnavailable(format!(
                "COLMAP binary '{}' not installed; using native Rust SfM/MVS pipeline",
                self.colmap_bin
            )));
        }
        let status = Command::new(&self.colmap_bin)
            .arg("automatic_reconstructor")
            .arg("--workspace_path")
            .arg(workspace_dir)
            .arg("--image_path")
            .arg(image_dir)
            .arg("--dense")
            .arg("0")
            .status()
            .map_err(|e| ArError::Processing(format!("COLMAP spawn failed: {e}")))?;
        if !status.success() {
            return Err(ArError::Processing(format!(
                "COLMAP exited with status {status}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_assessment_rejects_blank_and_blurry_frames() {
        let blank = DynamicImage::new_rgb8(200, 200);
        let gray = GrayImageF32::from_dynamic(&blank);
        let (rep, _) = assess_image_quality(0, &blank, &gray, 0.00015, 25);
        assert!(!rep.accepted);
        assert!(rep.rejection_reason.is_some());
    }
}
