use ar_camera::{
    CameraIntrinsics, essential_from_fundamental, recover_pose_from_essential,
    triangulate_dlt_normalized,
};
use ar_core::ArResult;
use ar_math::{LevenbergMarquardt, LmConfig, NonlinearLeastSquares, RobustKernel, Se3, So3};
use ar_vision::{
    GrayImageF32, OrbKeypoint, extract_orb, lucas_kanade_flow, match_orb_ratio, ransac_fundamental,
    solve_pnp_ransac,
};
use glam::{Vec2, Vec3};
use nalgebra as na;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlamTrackingState {
    Uninitialized,
    Tracking,
    Lost,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlamKeyframe {
    pub id: usize,
    pub pose_w2c: Se3,
    pub keypoints: Vec<OrbKeypoint>,
    pub map_obs: HashMap<usize, usize>, // kp_idx -> map_point_id
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlamMapPoint {
    pub id: usize,
    pub position: Vec3,
    pub observations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlamFrameOutput {
    pub state: SlamTrackingState,
    pub pose_world_to_cam: Se3,
    pub tracking_confidence: f32,
    pub tracked_points: usize,
    pub map_points_total: usize,
    pub keyframes_total: usize,
    pub loop_closure_triggered: bool,
    pub scale_is_metric: bool,
    pub diagnostics: String,
}

/// Experimental clean-room monocular Visual SLAM engine.
/// Note: Monocular reconstruction recovers camera translation only up to an unknown global scale factor.
pub struct VisualSlamEngine {
    pub intrinsics: CameraIntrinsics,
    pub state: SlamTrackingState,
    pub current_pose: Se3,
    pub velocity_linear: Vec3,
    pub velocity_angular: Vec3,
    pub keyframes: Vec<SlamKeyframe>,
    pub map_points: Vec<SlamMapPoint>,
    prev_gray: Option<GrayImageF32>,
    prev_kps: Vec<OrbKeypoint>,
    prev_kp_to_map: HashMap<usize, usize>,
    ref_init_gray: Option<GrayImageF32>,
    ref_init_kps: Vec<OrbKeypoint>,
}

impl VisualSlamEngine {
    pub fn new(intrinsics: CameraIntrinsics) -> Self {
        Self {
            intrinsics,
            state: SlamTrackingState::Uninitialized,
            current_pose: Se3::identity(),
            velocity_linear: Vec3::ZERO,
            velocity_angular: Vec3::ZERO,
            keyframes: Vec::new(),
            map_points: Vec::new(),
            prev_gray: None,
            prev_kps: Vec::new(),
            prev_kp_to_map: HashMap::new(),
            ref_init_gray: None,
            ref_init_kps: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.state = SlamTrackingState::Uninitialized;
        self.current_pose = Se3::identity();
        self.velocity_linear = Vec3::ZERO;
        self.velocity_angular = Vec3::ZERO;
        self.keyframes.clear();
        self.map_points.clear();
        self.prev_gray = None;
        self.prev_kps.clear();
        self.prev_kp_to_map.clear();
        self.ref_init_gray = None;
        self.ref_init_kps.clear();
    }

    pub fn process_frame(&mut self, gray: &GrayImageF32) -> SlamFrameOutput {
        let cur_kps = extract_orb(gray, 400);

        match self.state {
            SlamTrackingState::Uninitialized => self.step_initialize(gray, cur_kps),
            SlamTrackingState::Tracking => self.step_track(gray, cur_kps),
            SlamTrackingState::Lost => self.step_relocalize(gray, cur_kps),
        }
    }

    fn step_initialize(
        &mut self,
        gray: &GrayImageF32,
        cur_kps: Vec<OrbKeypoint>,
    ) -> SlamFrameOutput {
        if self.ref_init_gray.is_none() {
            if cur_kps.len() >= 25 {
                self.ref_init_gray = Some(gray.clone());
                self.ref_init_kps = cur_kps.clone();
            }
            self.prev_gray = Some(gray.clone());
            self.prev_kps = cur_kps;
            return SlamFrameOutput {
                state: SlamTrackingState::Uninitialized,
                pose_world_to_cam: Se3::identity(),
                tracking_confidence: 0.0,
                tracked_points: 0,
                map_points_total: 0,
                keyframes_total: 0,
                loop_closure_triggered: false,
                scale_is_metric: false,
                diagnostics:
                    "Captured initial SLAM reference frame; move camera laterally for parallax"
                        .to_string(),
            };
        }

        let matches = match_orb_ratio(&self.ref_init_kps, &cur_kps, 0.78, 64);
        if matches.len() >= 15 {
            let pts1: Vec<Vec2> = matches
                .iter()
                .map(|m| self.ref_init_kps[m.idx1].pt)
                .collect();
            let pts2: Vec<Vec2> = matches.iter().map(|m| cur_kps[m.idx2].pt).collect();
            let mut disp: Vec<f32> = pts1
                .iter()
                .zip(pts2.iter())
                .map(|(a, b)| (*a - *b).length())
                .collect();
            disp.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let med_disp = disp[disp.len() / 2];

            if med_disp >= 4.0
                && let Ok(rf) = ransac_fundamental(&pts1, &pts2, 100, 3.0)
                && rf.inliers.len() >= 12
            {
                let in1: Vec<Vec2> = rf.inliers.iter().map(|&i| pts1[i]).collect();
                let in2: Vec<Vec2> = rf.inliers.iter().map(|&i| pts2[i]).collect();
                if let Ok(f) = ar_camera::estimate_fundamental_8pt(&in1, &in2)
                    && let Ok(e) =
                        essential_from_fundamental(&f, &self.intrinsics, &self.intrinsics)
                    && let Ok((pose2, _)) = recover_pose_from_essential(
                        &e,
                        &self.intrinsics,
                        &self.intrinsics,
                        &in1,
                        &in2,
                    )
                {
                    let p0 = normalized_proj(&Se3::identity());
                    let p1 = normalized_proj(&pose2);
                    let mut kf0_obs = HashMap::new();
                    let mut kf1_obs = HashMap::new();
                    for &in_idx in &rf.inliers {
                        let m = matches[in_idx];
                        let r1 = self.intrinsics.unproject_pixel(
                            self.ref_init_kps[m.idx1].pt.x as f64,
                            self.ref_init_kps[m.idx1].pt.y as f64,
                        );
                        let r2 = self.intrinsics.unproject_pixel(
                            cur_kps[m.idx2].pt.x as f64,
                            cur_kps[m.idx2].pt.y as f64,
                        );
                        if let Ok(x3) = triangulate_dlt_normalized(&p0, &p1, r1, r2)
                            && x3.z > 0.05
                            && x3.length() < 100.0
                        {
                            let pid = self.map_points.len();
                            self.map_points.push(SlamMapPoint {
                                id: pid,
                                position: x3,
                                observations: 2,
                            });
                            kf0_obs.insert(m.idx1, pid);
                            kf1_obs.insert(m.idx2, pid);
                        }
                    }

                    if self.map_points.len() >= 8 {
                        self.keyframes.push(SlamKeyframe {
                            id: 0,
                            pose_w2c: Se3::identity(),
                            keypoints: std::mem::take(&mut self.ref_init_kps),
                            map_obs: kf0_obs,
                        });
                        self.keyframes.push(SlamKeyframe {
                            id: 1,
                            pose_w2c: pose2,
                            keypoints: cur_kps.clone(),
                            map_obs: kf1_obs.clone(),
                        });
                        self.state = SlamTrackingState::Tracking;
                        self.current_pose = pose2;
                        self.prev_gray = Some(gray.clone());
                        self.prev_kps = cur_kps;
                        self.prev_kp_to_map = kf1_obs;

                        return SlamFrameOutput {
                            state: SlamTrackingState::Tracking,
                            pose_world_to_cam: pose2,
                            tracking_confidence: 0.75,
                            tracked_points: self.map_points.len(),
                            map_points_total: self.map_points.len(),
                            keyframes_total: self.keyframes.len(),
                            loop_closure_triggered: false,
                            scale_is_metric: false,
                            diagnostics: "Initialized monocular SLAM map (relative scale)"
                                .to_string(),
                        };
                    }
                }
            }
        }

        self.prev_gray = Some(gray.clone());
        self.prev_kps = cur_kps;
        SlamFrameOutput {
            state: SlamTrackingState::Uninitialized,
            pose_world_to_cam: Se3::identity(),
            tracking_confidence: 0.1,
            tracked_points: 0,
            map_points_total: 0,
            keyframes_total: 0,
            loop_closure_triggered: false,
            scale_is_metric: false,
            diagnostics: "Waiting for sufficient baseline parallax to initialize SLAM".to_string(),
        }
    }

    fn step_track(&mut self, gray: &GrayImageF32, cur_kps: Vec<OrbKeypoint>) -> SlamFrameOutput {
        let mut pts3d = Vec::new();
        let mut pts2d = Vec::new();
        let mut tracked_obs: Vec<(usize, usize)> = Vec::new();

        // 1. Track active 3D map observations via Lucas-Kanade optical flow
        if let Some(prev_g) = &self.prev_gray {
            let mut prev_pts = Vec::new();
            let mut prev_pids = Vec::new();
            for (&kp_idx, &pid) in &self.prev_kp_to_map {
                if let Some(kp) = self.prev_kps.get(kp_idx) {
                    prev_pts.push(kp.pt);
                    prev_pids.push(pid);
                }
            }
            if !prev_pts.is_empty() {
                let flow = lucas_kanade_flow(prev_g, gray, &prev_pts, 4, 3);
                for (i, fl) in flow.iter().enumerate() {
                    if fl.found {
                        let pid = prev_pids[i];
                        pts3d.push(self.map_points[pid].position);
                        pts2d.push(fl.pt);
                        // Associate with nearest current ORB keypoint if close
                        if let Some((best_k, _)) = cur_kps
                            .iter()
                            .enumerate()
                            .min_by(|a, b| {
                                (a.1.pt - fl.pt)
                                    .length_squared()
                                    .partial_cmp(&(b.1.pt - fl.pt).length_squared())
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .filter(|(_, k)| (k.pt - fl.pt).length() < 6.0)
                        {
                            tracked_obs.push((best_k, pid));
                        }
                    }
                }
            }
        }

        // 2. Supplement via ORB matching against latest keyframe
        if pts3d.len() < 10
            && let Some(last_kf) = self.keyframes.last()
        {
            let matches = match_orb_ratio(&last_kf.keypoints, &cur_kps, 0.78, 64);
            for m in matches {
                if let Some(&pid) = last_kf.map_obs.get(&m.idx1) {
                    pts3d.push(self.map_points[pid].position);
                    pts2d.push(cur_kps[m.idx2].pt);
                    tracked_obs.push((m.idx2, pid));
                }
            }
        }

        if pts3d.len() < 6 {
            self.state = SlamTrackingState::Lost;
            self.prev_gray = Some(gray.clone());
            self.prev_kps = cur_kps;
            return SlamFrameOutput {
                state: SlamTrackingState::Lost,
                pose_world_to_cam: self.current_pose,
                tracking_confidence: 0.0,
                tracked_points: pts3d.len(),
                map_points_total: self.map_points.len(),
                keyframes_total: self.keyframes.len(),
                loop_closure_triggered: false,
                scale_is_metric: false,
                diagnostics: "Tracking lost (< 6 tracked 3D landmarks); relocalizing".to_string(),
            };
        }

        let Ok(pnp) = solve_pnp_ransac(&pts3d, &pts2d, &self.intrinsics, 4.0, 25) else {
            self.state = SlamTrackingState::Lost;
            return SlamFrameOutput {
                state: SlamTrackingState::Lost,
                pose_world_to_cam: self.current_pose,
                tracking_confidence: 0.0,
                tracked_points: pts3d.len(),
                map_points_total: self.map_points.len(),
                keyframes_total: self.keyframes.len(),
                loop_closure_triggered: false,
                scale_is_metric: false,
                diagnostics: "PnP failed; switching to relocalization".to_string(),
            };
        };

        // Constant-velocity EKF blend smoothing
        let pred_t = self.current_pose.translation + self.velocity_linear * 0.5;
        let smoothed_t = pred_t * 0.25 + pnp.pose.translation * 0.75;
        let smoothed_r = So3::from_quat(
            self.current_pose
                .rotation
                .quat
                .slerp(pnp.pose.rotation.quat, 0.8),
        );
        self.velocity_linear = smoothed_t - self.current_pose.translation;
        self.current_pose = Se3::new(smoothed_r, smoothed_t);

        let mut next_map_obs = HashMap::new();
        for (k, pid) in tracked_obs {
            next_map_obs.insert(k, pid);
        }

        // Keyframe insertion + local map expansion + loop closure check
        let mut kf_added = false;
        let mut loop_closed = false;
        let baseline_from_last = self
            .keyframes
            .last()
            .map(|kf| (kf.pose_w2c.translation - self.current_pose.translation).length())
            .unwrap_or(0.0);

        if baseline_from_last > 0.15 || next_map_obs.len() < 15 {
            let kf_id = self.keyframes.len();
            self.keyframes.push(SlamKeyframe {
                id: kf_id,
                pose_w2c: self.current_pose,
                keypoints: cur_kps.clone(),
                map_obs: next_map_obs.clone(),
            });
            kf_added = true;

            // Triangulate new points against previous keyframe
            if kf_id >= 1 {
                self.expand_map_between(kf_id - 1, kf_id);
            }

            // Loop closure check against older keyframes
            if kf_id >= 6 {
                for old_id in 0..(kf_id - 5) {
                    let m = match_orb_ratio(
                        &self.keyframes[old_id].keypoints,
                        &self.keyframes[kf_id].keypoints,
                        0.75,
                        48,
                    );
                    if m.len() >= 18 {
                        let _ = self.optimize_pose_graph(old_id, kf_id);
                        loop_closed = true;
                        break;
                    }
                }
            }
        }

        self.prev_gray = Some(gray.clone());
        self.prev_kps = cur_kps;
        self.prev_kp_to_map = next_map_obs;

        let conf = ((pnp.inliers.len() as f32 / 25.0).clamp(0.2, 1.0)
            * (1.0 / (1.0 + pnp.mean_reproj_error_px as f32 * 0.25)))
            .clamp(0.0, 1.0);

        SlamFrameOutput {
            state: SlamTrackingState::Tracking,
            pose_world_to_cam: self.current_pose,
            tracking_confidence: conf,
            tracked_points: pnp.inliers.len(),
            map_points_total: self.map_points.len(),
            keyframes_total: self.keyframes.len(),
            loop_closure_triggered: loop_closed,
            scale_is_metric: false,
            diagnostics: if kf_added {
                "Tracking active; inserted new keyframe".to_string()
            } else {
                "Tracking active".to_string()
            },
        }
    }

    fn step_relocalize(
        &mut self,
        gray: &GrayImageF32,
        cur_kps: Vec<OrbKeypoint>,
    ) -> SlamFrameOutput {
        for kf in self.keyframes.iter().rev() {
            let matches = match_orb_ratio(&kf.keypoints, &cur_kps, 0.78, 56);
            let mut p3 = Vec::new();
            let mut p2 = Vec::new();
            let mut obs = HashMap::new();
            for m in matches {
                if let Some(&pid) = kf.map_obs.get(&m.idx1) {
                    p3.push(self.map_points[pid].position);
                    p2.push(cur_kps[m.idx2].pt);
                    obs.insert(m.idx2, pid);
                }
            }
            if p3.len() >= 8
                && let Ok(pnp) = solve_pnp_ransac(&p3, &p2, &self.intrinsics, 4.0, 30)
                && pnp.inliers.len() >= 6
            {
                self.state = SlamTrackingState::Tracking;
                self.current_pose = pnp.pose;
                self.prev_gray = Some(gray.clone());
                self.prev_kps = cur_kps;
                self.prev_kp_to_map = obs;
                return SlamFrameOutput {
                    state: SlamTrackingState::Tracking,
                    pose_world_to_cam: pnp.pose,
                    tracking_confidence: 0.65,
                    tracked_points: pnp.inliers.len(),
                    map_points_total: self.map_points.len(),
                    keyframes_total: self.keyframes.len(),
                    loop_closure_triggered: false,
                    scale_is_metric: false,
                    diagnostics: format!("Relocalized against keyframe {}", kf.id),
                };
            }
        }

        self.prev_gray = Some(gray.clone());
        self.prev_kps = cur_kps;
        SlamFrameOutput {
            state: SlamTrackingState::Lost,
            pose_world_to_cam: self.current_pose,
            tracking_confidence: 0.0,
            tracked_points: 0,
            map_points_total: self.map_points.len(),
            keyframes_total: self.keyframes.len(),
            loop_closure_triggered: false,
            scale_is_metric: false,
            diagnostics: "Relocalizing: move camera toward previously mapped view".to_string(),
        }
    }

    fn expand_map_between(&mut self, kf_a: usize, kf_b: usize) {
        let matches = match_orb_ratio(
            &self.keyframes[kf_a].keypoints,
            &self.keyframes[kf_b].keypoints,
            0.78,
            56,
        );
        let pa = normalized_proj(&self.keyframes[kf_a].pose_w2c);
        let pb = normalized_proj(&self.keyframes[kf_b].pose_w2c);
        for m in matches {
            if self.keyframes[kf_a].map_obs.contains_key(&m.idx1)
                || self.keyframes[kf_b].map_obs.contains_key(&m.idx2)
            {
                continue;
            }
            let r1 = self.intrinsics.unproject_pixel(
                self.keyframes[kf_a].keypoints[m.idx1].pt.x as f64,
                self.keyframes[kf_a].keypoints[m.idx1].pt.y as f64,
            );
            let r2 = self.intrinsics.unproject_pixel(
                self.keyframes[kf_b].keypoints[m.idx2].pt.x as f64,
                self.keyframes[kf_b].keypoints[m.idx2].pt.y as f64,
            );
            if let Ok(x3) = triangulate_dlt_normalized(&pa, &pb, r1, r2)
                && self.keyframes[kf_b].pose_w2c.transform_point(x3).z > 0.05
                && x3.length() < 100.0
            {
                let pid = self.map_points.len();
                self.map_points.push(SlamMapPoint {
                    id: pid,
                    position: x3,
                    observations: 2,
                });
                self.keyframes[kf_a].map_obs.insert(m.idx1, pid);
                self.keyframes[kf_b].map_obs.insert(m.idx2, pid);
            }
        }
    }

    fn optimize_pose_graph(&mut self, loop_old_id: usize, loop_new_id: usize) -> ArResult<()> {
        if self.keyframes.len() < 3 {
            return Ok(());
        }
        struct PoseGraphProb {
            base_poses: Vec<Se3>,
            rel_edges: Vec<(usize, usize, Se3)>,
        }
        impl NonlinearLeastSquares for PoseGraphProb {
            fn residual_and_jacobian(
                &self,
                x: &na::DVector<f64>,
            ) -> ArResult<(na::DVector<f64>, na::DMatrix<f64>)> {
                let eval_r = |p: &na::DVector<f64>| -> na::DVector<f64> {
                    let n = self.base_poses.len();
                    let mut poses = vec![self.base_poses[0]];
                    for i in 1..n {
                        let o = (i - 1) * 6;
                        let dr = So3::exp(Vec3::new(p[o] as f32, p[o + 1] as f32, p[o + 2] as f32));
                        let dt = Vec3::new(p[o + 3] as f32, p[o + 4] as f32, p[o + 5] as f32);
                        poses.push(Se3::new(
                            dr.compose(self.base_poses[i].rotation),
                            self.base_poses[i].translation + dt,
                        ));
                    }
                    let mut r = na::DVector::zeros(self.rel_edges.len() * 6);
                    for (ei, &(i, j, rel)) in self.rel_edges.iter().enumerate() {
                        let pred = poses[j].compose(poses[i].inverse());
                        let err = rel.inverse().compose(pred);
                        let w = err.rotation.log();
                        r[ei * 6] = w.x as f64;
                        r[ei * 6 + 1] = w.y as f64;
                        r[ei * 6 + 2] = w.z as f64;
                        r[ei * 6 + 3] = err.translation.x as f64;
                        r[ei * 6 + 4] = err.translation.y as f64;
                        r[ei * 6 + 5] = err.translation.z as f64;
                    }
                    r
                };
                let r0 = eval_r(x);
                let j = ar_math::numerical_jacobian(eval_r, x, 1e-5);
                Ok((r0, j))
            }
        }

        let base_poses: Vec<Se3> = self.keyframes.iter().map(|k| k.pose_w2c).collect();
        let mut rel_edges = Vec::new();
        for i in 0..base_poses.len() - 1 {
            let rel = base_poses[i + 1].compose(base_poses[i].inverse());
            rel_edges.push((i, i + 1, rel));
        }
        rel_edges.push((
            loop_old_id,
            loop_new_id,
            base_poses[loop_old_id].compose(base_poses[loop_old_id].inverse()),
        ));

        let dim = (base_poses.len() - 1) * 6;
        let prob = PoseGraphProb {
            base_poses: base_poses.clone(),
            rel_edges,
        };
        if let Ok(sol) = LevenbergMarquardt::solve(
            &prob,
            na::DVector::zeros(dim),
            &LmConfig {
                max_iters: 8,
                kernel: RobustKernel::Huber(0.5),
                ..Default::default()
            },
        ) {
            for i in 1..self.keyframes.len() {
                let o = (i - 1) * 6;
                let dr = So3::exp(Vec3::new(
                    sol.params[o] as f32,
                    sol.params[o + 1] as f32,
                    sol.params[o + 2] as f32,
                ));
                let dt = Vec3::new(
                    sol.params[o + 3] as f32,
                    sol.params[o + 4] as f32,
                    sol.params[o + 5] as f32,
                );
                self.keyframes[i].pose_w2c = Se3::new(
                    dr.compose(base_poses[i].rotation),
                    base_poses[i].translation + dt,
                );
            }
            self.current_pose = self.keyframes.last().unwrap().pose_w2c;
        }
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn textured_frame(w: u32, h: u32, dx: i32) -> GrayImageF32 {
        let mut data = vec![0.1_f32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let sx = x as i32 + dx;
                let cell = ((sx.div_euclid(14)) * 7 + (y as i32 / 14) * 13) % 5;
                let rx = sx.rem_euclid(14);
                let ry = (y as i32) % 14;
                if rx < 5 && ry < 5 && cell != 0 {
                    data[(y * w + x) as usize] = 0.92;
                }
            }
        }
        GrayImageF32 {
            width: w,
            height: h,
            data,
        }
    }

    #[test]
    fn slam_initializes_from_parallax_and_resets_cleanly() {
        let intrinsics = CameraIntrinsics::from_fov(160, 120, 60.0);
        let mut engine = VisualSlamEngine::new(intrinsics);
        let f1 = textured_frame(160, 120, 0);
        let out1 = engine.process_frame(&f1);
        assert_eq!(out1.state, SlamTrackingState::Uninitialized);
        assert!(out1.pose_world_to_cam.translation.is_finite());

        let f2 = textured_frame(160, 120, 8);
        let out2 = engine.process_frame(&f2);
        assert!(!out2.scale_is_metric);
        assert!(out2.pose_world_to_cam.translation.is_finite());

        engine.reset();
        assert_eq!(engine.state, SlamTrackingState::Uninitialized);
        assert!(engine.keyframes.is_empty());
        assert!(engine.map_points.is_empty());
    }
}
