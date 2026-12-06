use ar_core::{ArError, ArResult};
use ar_math::{Se3, project_to_so3};
use glam::Vec3;
use nalgebra as na;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackingMode {
    WebXrImmersiveAr,
    AppleQuickLook,
    AndroidSceneViewer,
    ExperimentalMonocularSlam,
    CameraOverlay,
    Interactive3dViewer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpatialAnchor {
    pub id: String,
    pub pose: Se3,
    pub scale: Vec3,
    pub is_metric: bool,
    pub confidence: f32,
}

impl SpatialAnchor {
    pub fn new(pose: Se3, scale: Vec3, is_metric: bool, confidence: f32) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            pose,
            scale,
            is_metric,
            confidence,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedPlane {
    pub center: Vec3,
    pub normal: Vec3,
    pub inlier_count: usize,
    pub extent_radius: f32,
}

/// Detect dominant planar surface from a 3D point cloud using deterministic RANSAC.
pub fn detect_plane_ransac(points: &[Vec3], dist_thresh: f32) -> Option<DetectedPlane> {
    if points.len() < 3 {
        return None;
    }
    let step = (points.len() / 24).max(1);
    let mut best_inliers = Vec::new();
    let mut best_normal = Vec3::Y;

    for i in (0..points.len()).step_by(step) {
        let j = (i + step) % points.len();
        let k = (i + step * 2) % points.len();
        if i == j || j == k || i == k {
            continue;
        }
        let n_raw = (points[j] - points[i]).cross(points[k] - points[i]);
        let len = n_raw.length();
        if len < 1e-5 {
            continue;
        }
        let mut n = n_raw / len;
        if n.y < 0.0 {
            n = -n;
        }
        let d = -n.dot(points[i]);
        let inliers: Vec<Vec3> = points
            .iter()
            .copied()
            .filter(|&p| (n.dot(p) + d).abs() <= dist_thresh)
            .collect();
        if inliers.len() > best_inliers.len() {
            best_inliers = inliers;
            best_normal = n;
        }
    }

    if best_inliers.len() < 3 {
        return None;
    }
    let center =
        best_inliers.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / best_inliers.len() as f32;
    let extent_radius = best_inliers
        .iter()
        .map(|&p| (p - center).length())
        .fold(0.0_f32, f32::max);

    Some(DetectedPlane {
        center,
        normal: best_normal,
        inlier_count: best_inliers.len(),
        extent_radius,
    })
}

/// Ray-plane hit test returning intersection point for AR surface placement.
pub fn ray_plane_hit_test(
    ray_origin: Vec3,
    ray_dir: Vec3,
    plane_point: Vec3,
    plane_normal: Vec3,
) -> Option<Vec3> {
    let denom = plane_normal.dot(ray_dir);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (plane_point - ray_origin).dot(plane_normal) / denom;
    if t > 0.0 {
        Some(ray_origin + ray_dir * t)
    } else {
        None
    }
}

/// Estimate rigid head pose (SE3) + uniform scale from canonical 3D face landmarks to observed 3D landmarks (Umeyama / Kabsch SVD).
pub fn fit_face_accessory_pose(
    canonical_pts: &[Vec3],
    observed_pts: &[Vec3],
) -> ArResult<(Se3, f32)> {
    if canonical_pts.len() < 3 || canonical_pts.len() != observed_pts.len() {
        return Err(ArError::Validation(
            "face pose fit requires >= 3 corresponding landmarks".to_string(),
        ));
    }
    let n = canonical_pts.len() as f64;
    let mu_a = canonical_pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / n as f32;
    let mu_b = observed_pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / n as f32;

    let mut cov = na::Matrix3::<f64>::zeros();
    let mut var_a = 0.0_f64;
    for (&a, &b) in canonical_pts.iter().zip(observed_pts.iter()) {
        let da = na::Vector3::new(
            (a.x - mu_a.x) as f64,
            (a.y - mu_a.y) as f64,
            (a.z - mu_a.z) as f64,
        );
        let db = na::Vector3::new(
            (b.x - mu_b.x) as f64,
            (b.y - mu_b.y) as f64,
            (b.z - mu_b.z) as f64,
        );
        var_a += da.norm_squared();
        cov += db * da.transpose();
    }
    let r = project_to_so3(&cov)?;
    let trace_s = (r.transpose() * cov).trace();
    let scale = (trace_s / var_a.max(1e-8)).clamp(0.1, 10.0) as f32;
    let mu_a_na = na::Vector3::new(mu_a.x as f64, mu_a.y as f64, mu_a.z as f64);
    let mu_b_na = na::Vector3::new(mu_b.x as f64, mu_b.y as f64, mu_b.z as f64);
    let t = mu_b_na - (scale as f64) * (r * mu_a_na);
    Ok((Se3::from_rt_na(&r, &t), scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_math::So3;

    #[test]
    fn plane_hit_test_and_face_kabsch_pose_fit() {
        let pts = vec![
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.5, 0.001, 0.2),
        ];
        let plane = detect_plane_ransac(&pts, 0.02).unwrap();
        assert!(plane.normal.y > 0.99);
        let hit = ray_plane_hit_test(
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
            plane.center,
            plane.normal,
        )
        .unwrap();
        assert!(hit.y.abs() < 0.02);

        let canon = vec![
            Vec3::new(-0.1, 0.05, 0.0),
            Vec3::new(0.1, 0.05, 0.0),
            Vec3::new(0.0, -0.08, 0.05),
        ];
        let true_pose = Se3::new(
            So3::exp(Vec3::new(0.1, -0.25, 0.05)),
            Vec3::new(0.2, 0.1, -0.6),
        );
        let obs: Vec<Vec3> = canon
            .iter()
            .map(|&p| true_pose.transform_point(p * 1.5))
            .collect();
        let (est, sc) = fit_face_accessory_pose(&canon, &obs).unwrap();
        assert!((sc - 1.5).abs() < 1e-3);
        assert!((est.translation - true_pose.translation).length() < 1e-3);
    }
}
