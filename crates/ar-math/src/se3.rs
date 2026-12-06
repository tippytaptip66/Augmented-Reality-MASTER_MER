use glam::{Mat3, Mat4, Quat, Vec3};
use nalgebra as na;
use serde::{Deserialize, Serialize};

/// Element of SO(3) stored internally as a unit quaternion.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct So3 {
    pub quat: Quat,
}

impl Default for So3 {
    fn default() -> Self {
        Self::identity()
    }
}

impl So3 {
    pub fn identity() -> Self {
        Self {
            quat: Quat::IDENTITY,
        }
    }

    pub fn from_quat(q: Quat) -> Self {
        Self {
            quat: q.normalize(),
        }
    }

    pub fn from_matrix3(m: Mat3) -> Self {
        Self {
            quat: Quat::from_mat3(&m).normalize(),
        }
    }

    pub fn to_matrix3(self) -> Mat3 {
        Mat3::from_quat(self.quat)
    }

    pub fn to_na_matrix3(self) -> na::Matrix3<f64> {
        let m = self.to_matrix3();
        na::Matrix3::new(
            m.x_axis.x as f64,
            m.y_axis.x as f64,
            m.z_axis.x as f64,
            m.x_axis.y as f64,
            m.y_axis.y as f64,
            m.z_axis.y as f64,
            m.x_axis.z as f64,
            m.y_axis.z as f64,
            m.z_axis.z as f64,
        )
    }

    /// Exponential map so(3) -> SO(3) via Rodrigues' formula with small-angle Taylor series.
    pub fn exp(omega: Vec3) -> Self {
        let theta2 = omega.length_squared();
        if theta2 < 1e-12 {
            // Taylor approximation for half-angle sin(theta/2)/theta
            let half = 0.5 - theta2 / 48.0;
            let w = 1.0 - theta2 / 8.0;
            Self {
                quat: Quat::from_xyzw(omega.x * half, omega.y * half, omega.z * half, w)
                    .normalize(),
            }
        } else {
            let theta = theta2.sqrt();
            Self {
                quat: Quat::from_axis_angle(omega / theta, theta).normalize(),
            }
        }
    }

    /// Logarithm map SO(3) -> so(3) axis-angle vector.
    pub fn log(self) -> Vec3 {
        let q = if self.quat.w < 0.0 {
            -self.quat
        } else {
            self.quat
        };
        let v = Vec3::new(q.x, q.y, q.z);
        let sin_half = v.length();
        if sin_half < 1e-7 {
            v * 2.0
        } else {
            let angle = 2.0 * sin_half.atan2(q.w);
            (v / sin_half) * angle
        }
    }

    pub fn inverse(self) -> Self {
        Self {
            quat: self.quat.conjugate(),
        }
    }

    pub fn compose(self, rhs: Self) -> Self {
        Self {
            quat: (self.quat * rhs.quat).normalize(),
        }
    }

    pub fn rotate_point(self, p: Vec3) -> Vec3 {
        self.quat * p
    }
}

/// Rigid transformation in SE(3): x' = R * x + t.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Se3 {
    pub rotation: So3,
    pub translation: Vec3,
}

impl Default for Se3 {
    fn default() -> Self {
        Self::identity()
    }
}

impl Se3 {
    pub fn identity() -> Self {
        Self {
            rotation: So3::identity(),
            translation: Vec3::ZERO,
        }
    }

    pub fn new(rotation: So3, translation: Vec3) -> Self {
        Self {
            rotation,
            translation,
        }
    }

    pub fn from_rt_na(r: &na::Matrix3<f64>, t: &na::Vector3<f64>) -> Self {
        let mat = Mat3::from_cols(
            Vec3::new(r[(0, 0)] as f32, r[(1, 0)] as f32, r[(2, 0)] as f32),
            Vec3::new(r[(0, 1)] as f32, r[(1, 1)] as f32, r[(2, 1)] as f32),
            Vec3::new(r[(0, 2)] as f32, r[(1, 2)] as f32, r[(2, 2)] as f32),
        );
        Self {
            rotation: So3::from_matrix3(mat),
            translation: Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32),
        }
    }

    pub fn to_mat4(self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation.quat, self.translation)
    }

    pub fn from_mat4(m: Mat4) -> Self {
        let (_, q, t) = m.to_scale_rotation_translation();
        Self {
            rotation: So3::from_quat(q),
            translation: t,
        }
    }

    pub fn inverse(self) -> Self {
        let r_inv = self.rotation.inverse();
        let t_inv = -(r_inv.rotate_point(self.translation));
        Self {
            rotation: r_inv,
            translation: t_inv,
        }
    }

    pub fn compose(self, rhs: Self) -> Self {
        Self {
            rotation: self.rotation.compose(rhs.rotation),
            translation: self.rotation.rotate_point(rhs.translation) + self.translation,
        }
    }

    pub fn transform_point(self, p: Vec3) -> Vec3 {
        self.rotation.rotate_point(p) + self.translation
    }
}

pub fn perspective_rh(fov_y_rad: f32, aspect: f32, z_near: f32, z_far: f32) -> Mat4 {
    Mat4::perspective_rh(fov_y_rad, aspect.max(1e-4), z_near.max(1e-5), z_far)
}

pub fn look_at_view(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
    Mat4::look_at_rh(eye, target, up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn se3_identity_inverse_and_rodrigues() {
        let r = So3::exp(Vec3::new(0.4, -0.7, 0.2));
        let m = r.to_matrix3();
        assert!((m.determinant() - 1.0).abs() < 1e-5);
        assert!((r.log() - Vec3::new(0.4, -0.7, 0.2)).length() < 1e-5);

        let tiny = So3::exp(Vec3::new(1e-8, -2e-8, 3e-8));
        assert!((tiny.log() - Vec3::new(1e-8, -2e-8, 3e-8)).length() < 1e-6);

        let pose = Se3::new(r, Vec3::new(1.5, -2.0, 4.25));
        let id = pose.compose(pose.inverse());
        assert!((id.translation).length() < 1e-5);
        assert!(id.rotation.log().length() < 1e-5);
    }

    proptest! {
        #[test]
        fn prop_se3_inverse_roundtrip(
            rx in -3.0f32..3.0, ry in -3.0f32..3.0, rz in -3.0f32..3.0,
            tx in -50.0f32..50.0, ty in -50.0f32..50.0, tz in -50.0f32..50.0,
            px in -10.0f32..10.0, py in -10.0f32..10.0, pz in -10.0f32..10.0,
        ) {
            let pose = Se3::new(So3::exp(Vec3::new(rx, ry, rz)), Vec3::new(tx, ty, tz));
            let p = Vec3::new(px, py, pz);
            let round = pose.inverse().transform_point(pose.transform_point(p));
            prop_assert!((round - p).length() < 1e-3);
        }
    }
}
