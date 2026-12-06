use glam::{Mat3, Mat4, Quat, Vec2, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct Gaussian2dProjection {
    pub uv: Vec2,
    pub depth: f32,
    pub conic: [f32; 3], // inverse 2D covariance (a_inv, b_inv, c_inv)
    pub radius_px: f32,
}

/// Compute 3D Gaussian covariance Sigma = R * S * S^T * R^T.
pub fn covariance_3d(rotation: Quat, scale: Vec3) -> Mat3 {
    let r = Mat3::from_quat(rotation.normalize());
    let s = Mat3::from_diagonal(scale);
    let m = r * s;
    m * m.transpose()
}

/// Project a 3D Gaussian into screen-space 2D EWA splat parameters (Kerbl et al. 2023).
pub fn project_gaussian_2d(
    mean_world: Vec3,
    rotation: Quat,
    scale: Vec3,
    view: Mat4,
    fx: f32,
    fy: f32,
    cx: f32,
    cy: f32,
) -> Option<Gaussian2dProjection> {
    let p_view = view.transform_point3(mean_world);
    // Right-handed camera looks down -Z
    let z = -p_view.z;
    if z <= 0.05 {
        return None;
    }

    let sigma = covariance_3d(rotation, scale);
    let w = Mat3::from_mat4(view);
    let inv_z = 1.0 / z;
    let inv_z2 = inv_z * inv_z;

    // Perspective Jacobian evaluated in camera frame (note y/z flip vs image Y-down handled in screen coord)
    let j = Mat3::from_cols(
        Vec3::new(fx * inv_z, 0.0, 0.0),
        Vec3::new(0.0, fy * inv_z, 0.0),
        Vec3::new(fx * p_view.x * inv_z2, fy * p_view.y * inv_z2, 0.0),
    );
    let t = j * w;
    let cov = t * sigma * t.transpose();

    // Low-pass filter +0.3 px variance to avoid sub-pixel aliasing
    let a = cov.x_axis.x + 0.3;
    let b = cov.x_axis.y;
    let c = cov.y_axis.y + 0.3;
    let det = a * c - b * b;
    if det <= 1e-6 {
        return None;
    }
    let inv_det = 1.0 / det;
    let mid = 0.5 * (a + c);
    let lambda1 = mid + (mid * mid - det).max(0.0).sqrt();
    let radius_px = (3.0 * lambda1.sqrt()).ceil().max(1.0);

    let u = cx + fx * (p_view.x / z);
    let v = cy - fy * (p_view.y / z);

    Some(Gaussian2dProjection {
        uv: Vec2::new(u, v),
        depth: z,
        conic: [c * inv_det, -b * inv_det, a * inv_det],
        radius_px,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isotropic_gaussian_projects_to_symmetric_conic() {
        let cov = covariance_3d(Quat::IDENTITY, Vec3::splat(0.1));
        assert!((cov.x_axis.x - 0.01).abs() < 1e-6);
        let proj = project_gaussian_2d(
            Vec3::new(0.0, 0.0, -2.0),
            Quat::IDENTITY,
            Vec3::splat(0.1),
            Mat4::IDENTITY,
            500.0,
            500.0,
            320.0,
            240.0,
        )
        .unwrap();
        assert!((proj.uv.x - 320.0).abs() < 1e-4);
        assert!((proj.conic[0] - proj.conic[2]).abs() < 1e-4);
        assert!(proj.conic[1].abs() < 1e-5);
    }
}
