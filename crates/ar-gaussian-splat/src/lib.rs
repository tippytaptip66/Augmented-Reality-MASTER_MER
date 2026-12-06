use ar_camera::CameraIntrinsics;
use ar_core::{ArError, ArResult};
use ar_math::{AdamConfig, AdamState, Se3, project_gaussian_2d};
use ar_sfm::SparsePoint;
use glam::{Quat, Vec3};
use image::RgbaImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GaussianPrimitive {
    pub position: [f32; 3],
    pub log_scale: [f32; 3],
    pub rotation: [f32; 4], // xyzw
    pub opacity_logit: f32,
    pub sh_dc: [f32; 3],
    pub sh_rest: Vec<[f32; 3]>,
}

impl GaussianPrimitive {
    pub fn linear_scale(&self) -> Vec3 {
        Vec3::new(
            self.log_scale[0].clamp(-8.0, 2.0).exp(),
            self.log_scale[1].clamp(-8.0, 2.0).exp(),
            self.log_scale[2].clamp(-8.0, 2.0).exp(),
        )
    }

    pub fn opacity(&self) -> f32 {
        1.0 / (1.0 + (-self.opacity_logit).exp())
    }

    pub fn rgb_dc(&self) -> Vec3 {
        const C0: f32 = 0.28209479;
        Vec3::new(
            (0.5 + C0 * self.sh_dc[0]).clamp(0.0, 1.0),
            (0.5 + C0 * self.sh_dc[1]).clamp(0.0, 1.0),
            (0.5 + C0 * self.sh_dc[2]).clamp(0.0, 1.0),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GaussianSplatCloud {
    pub splats: Vec<GaussianPrimitive>,
    pub sh_degree: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplatTrainConfig {
    pub iterations: usize,
    pub densify_interval: usize,
    pub render_width: u32,
    pub render_height: u32,
    pub lr_pos: f32,
    pub lr_color: f32,
    pub lr_scale: f32,
    pub lr_opacity: f32,
}

impl Default for SplatTrainConfig {
    fn default() -> Self {
        Self {
            iterations: 30,
            densify_interval: 10,
            render_width: 128,
            render_height: 96,
            lr_pos: 0.005,
            lr_color: 0.02,
            lr_scale: 0.01,
            lr_opacity: 0.04,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplatTrainingMetrics {
    pub initial_splats: usize,
    pub final_splats: usize,
    pub final_loss: f32,
    pub psnr_db: f32,
    pub ssim_approx: f32,
}

pub struct SplatCameraTarget<'a> {
    pub intrinsics: CameraIntrinsics,
    pub world_to_cam: Se3,
    pub target_image: &'a RgbaImage,
}

impl GaussianSplatCloud {
    /// Initialize 3D Gaussians from SfM sparse point cloud using nearest-neighbor scale estimation.
    pub fn from_sparse_points(points: &[SparsePoint]) -> ArResult<Self> {
        if points.is_empty() {
            return Err(ArError::Validation(
                "cannot initialize 3DGS from empty point cloud".to_string(),
            ));
        }
        const C0: f32 = 0.28209479;
        let splats: Vec<GaussianPrimitive> = points
            .par_iter()
            .enumerate()
            .map(|(i, p)| {
                let pos = Vec3::from(p.position);
                let mut min_d2 = f32::INFINITY;
                for (j, q) in points.iter().enumerate() {
                    if i != j {
                        let d2 = (Vec3::from(q.position) - pos).length_squared();
                        if d2 < min_d2 && d2 > 1e-8 {
                            min_d2 = d2;
                        }
                    }
                }
                let s = if min_d2.is_finite() {
                    (min_d2.sqrt() * 0.5).clamp(0.01, 0.25)
                } else {
                    0.05
                };
                let ls = s.ln();
                let r = (p.color_rgb[0] as f32 / 255.0 - 0.5) / C0;
                let g = (p.color_rgb[1] as f32 / 255.0 - 0.5) / C0;
                let b = (p.color_rgb[2] as f32 / 255.0 - 0.5) / C0;
                GaussianPrimitive {
                    position: p.position,
                    log_scale: [ls, ls, ls],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    opacity_logit: 0.0, // sigmoid(0) = 0.5
                    sh_dc: [r, g, b],
                    sh_rest: Vec::new(),
                }
            })
            .collect();

        Ok(Self {
            splats,
            sh_degree: 0,
        })
    }

    /// Forward differentiable CPU tile/splat rasterizer returning RGB image buffer and per-splat gradients.
    pub fn render_and_backward(
        &self,
        cam: &CameraIntrinsics,
        world_to_cam: &Se3,
        target: Option<&RgbaImage>,
    ) -> (Vec<[f32; 3]>, f32, Vec<[f32; 10]>) {
        let w = cam.width as usize;
        let h = cam.height as usize;
        let view = world_to_cam.to_mat4();

        // Project & sort front-to-back
        let mut projected: Vec<(usize, ar_math::Gaussian2dProjection, Vec3, f32)> = self
            .splats
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let op = s.opacity();
                if op < 0.005 {
                    return None;
                }
                let proj = project_gaussian_2d(
                    Vec3::from(s.position),
                    Quat::from_array(s.rotation),
                    s.linear_scale(),
                    view,
                    cam.fx as f32,
                    cam.fy as f32,
                    cam.cx as f32,
                    cam.cy as f32,
                )?;
                if proj.uv.x + proj.radius_px < 0.0
                    || proj.uv.y + proj.radius_px < 0.0
                    || proj.uv.x - proj.radius_px >= w as f32
                    || proj.uv.y - proj.radius_px >= h as f32
                {
                    return None;
                }
                Some((i, proj, s.rgb_dc(), op))
            })
            .collect();
        projected.sort_by(|a, b| {
            a.1.depth
                .partial_cmp(&b.1.depth)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut img = vec![[0.0_f32; 3]; w * h];
        // Per-splat grads: [dpos(3), dscale(3), dopacity(1), dsh_dc(3)]
        let mut grads = vec![[0.0_f32; 10]; self.splats.len()];
        let mut total_l1 = 0.0_f32;

        // Parallelize per-scanline evaluation
        let row_outputs: Vec<(usize, Vec<[f32; 3]>, f32, Vec<(usize, [f32; 10])>)> = (0..h)
            .into_par_iter()
            .map(|py| {
                let mut row_rgb = vec![[0.0_f32; 3]; w];
                let mut row_l1 = 0.0_f32;
                let mut local_grads: Vec<(usize, [f32; 10])> = Vec::new();
                for px in 0..w {
                    let mut t_trans = 1.0_f32;
                    let mut acc = Vec3::ZERO;
                    let mut contribs: Vec<(usize, f32, Vec3, f32, f32, f32)> = Vec::new();

                    for (s_idx, proj, rgb, op) in &projected {
                        let dx = px as f32 + 0.5 - proj.uv.x;
                        let dy = py as f32 + 0.5 - proj.uv.y;
                        if dx.abs() > proj.radius_px || dy.abs() > proj.radius_px {
                            continue;
                        }
                        let power = -0.5
                            * (proj.conic[0] * dx * dx
                                + 2.0 * proj.conic[1] * dx * dy
                                + proj.conic[2] * dy * dy);
                        if power > 0.0 || power < -4.5 {
                            continue;
                        }
                        let g = power.exp();
                        let alpha = (op * g).min(0.99);
                        if alpha < 1.0 / 255.0 {
                            continue;
                        }
                        let weight = alpha * t_trans;
                        acc += *rgb * weight;
                        if target.is_some() {
                            contribs.push((*s_idx, weight, *rgb, g, *op, t_trans));
                        }
                        t_trans *= 1.0 - alpha;
                        if t_trans < 0.001 {
                            break;
                        }
                    }

                    row_rgb[px] = acc.to_array();
                    if let Some(tgt) = target {
                        let tx = (px as u32).min(tgt.width() - 1);
                        let ty = (py as u32).min(tgt.height() - 1);
                        let p = tgt.get_pixel(tx, ty);
                        let tgt_rgb = Vec3::new(
                            p[0] as f32 / 255.0,
                            p[1] as f32 / 255.0,
                            p[2] as f32 / 255.0,
                        );
                        let diff = acc - tgt_rgb;
                        row_l1 += diff.x.abs() + diff.y.abs() + diff.z.abs();
                        let dloss_dc = Vec3::new(diff.x.signum(), diff.y.signum(), diff.z.signum())
                            / (3.0 * (w * h) as f32);

                        const C0: f32 = 0.28209479;
                        let mut accum_after = Vec3::ZERO;
                        for &(s_idx, weight, rgb, g, op, t_before) in contribs.iter().rev() {
                            let mut gr = [0.0_f32; 10];
                            // dL / d(sh_dc)
                            gr[7] = dloss_dc.x * weight * C0;
                            gr[8] = dloss_dc.y * weight * C0;
                            gr[9] = dloss_dc.z * weight * C0;
                            // dL / d(alpha)
                            let dloss_dalpha = dloss_dc
                                .dot(rgb * t_before - accum_after / (1.0 - op * g).max(1e-4));
                            // d(alpha)/d(opacity_logit) = g * op * (1 - op)
                            gr[6] = dloss_dalpha * g * op * (1.0 - op);
                            // Approximate positional & scale gradient drivers for densification
                            let proj_pos = projected
                                .iter()
                                .find(|x| x.0 == s_idx)
                                .map(|x| x.1.uv)
                                .unwrap_or(glam::Vec2::ZERO);
                            let dx = px as f32 + 0.5 - proj_pos.x;
                            let dy = py as f32 + 0.5 - proj_pos.y;
                            gr[0] = dloss_dalpha * op * g * dx * 0.01;
                            gr[1] = dloss_dalpha * op * g * dy * 0.01;
                            gr[3] = dloss_dalpha * op * g * 0.02;
                            gr[4] = gr[3];
                            gr[5] = gr[3];
                            local_grads.push((s_idx, gr));
                            accum_after += rgb * weight;
                        }
                    }
                }
                (py, row_rgb, row_l1, local_grads)
            })
            .collect();

        for (py, row_rgb, row_l1, local_grads) in row_outputs {
            img[py * w..(py + 1) * w].copy_from_slice(&row_rgb);
            total_l1 += row_l1;
            for (s_idx, gr) in local_grads {
                for k in 0..10 {
                    grads[s_idx][k] += gr[k];
                }
            }
        }

        let mean_l1 = total_l1 / (3.0 * (w * h).max(1) as f32);
        (img, mean_l1, grads)
    }

    /// Optimize Gaussians with Adam + adaptive densification (clone/split/prune) and compute PSNR/SSIM.
    pub fn train(
        &mut self,
        targets: &[SplatCameraTarget<'_>],
        cfg: &SplatTrainConfig,
    ) -> ArResult<SplatTrainingMetrics> {
        if targets.is_empty() {
            return Err(ArError::Validation(
                "3DGS training requires at least 1 posed target image".to_string(),
            ));
        }
        let initial_splats = self.splats.len();
        let mut adam = AdamState::new(self.splats.len() * 10);
        let mut last_loss = 0.0_f32;

        for iter in 0..cfg.iterations.max(1) {
            let tgt = &targets[iter % targets.len()];
            let mut cam = tgt.intrinsics;
            let sx = cfg.render_width as f64 / cam.width.max(1) as f64;
            let sy = cfg.render_height as f64 / cam.height.max(1) as f64;
            cam.width = cfg.render_width;
            cam.height = cfg.render_height;
            cam.fx *= sx;
            cam.fy *= sy;
            cam.cx *= sx;
            cam.cy *= sy;

            let small_tgt = image::imageops::resize(
                tgt.target_image,
                cfg.render_width,
                cfg.render_height,
                image::imageops::FilterType::Triangle,
            );

            let (_rendered, loss, grads) =
                self.render_and_backward(&cam, &tgt.world_to_cam, Some(&small_tgt));
            last_loss = loss;

            let expected_len = self.splats.len() * 10;
            if adam.m.len() != expected_len {
                adam = AdamState::new(expected_len);
            }
            let mut flat_params = Vec::with_capacity(expected_len);
            let mut flat_grads = Vec::with_capacity(expected_len);
            for (i, s) in self.splats.iter().enumerate() {
                flat_params.extend_from_slice(&s.position);
                flat_params.extend_from_slice(&s.log_scale);
                flat_params.push(s.opacity_logit);
                flat_params.extend_from_slice(&s.sh_dc);

                let g = &grads[i];
                flat_grads.extend_from_slice(&[g[0], g[1], g[2]]);
                flat_grads.extend_from_slice(&[g[3], g[4], g[5]]);
                flat_grads.push(g[6]);
                flat_grads.extend_from_slice(&[g[7], g[8], g[9]]);
            }

            adam.step_in_place(
                &mut flat_params,
                &flat_grads,
                &AdamConfig {
                    lr: cfg.lr_color.max(cfg.lr_pos),
                    ..Default::default()
                },
            );

            for (i, s) in self.splats.iter_mut().enumerate() {
                let b = i * 10;
                s.position = [flat_params[b], flat_params[b + 1], flat_params[b + 2]];
                s.log_scale = [
                    flat_params[b + 3].clamp(-7.0, 0.5),
                    flat_params[b + 4].clamp(-7.0, 0.5),
                    flat_params[b + 5].clamp(-7.0, 0.5),
                ];
                s.opacity_logit = flat_params[b + 6].clamp(-6.0, 6.0);
                s.sh_dc = [flat_params[b + 7], flat_params[b + 8], flat_params[b + 9]];
            }

            if (iter + 1) % cfg.densify_interval.max(1) == 0 && iter + 1 < cfg.iterations {
                self.densify_and_prune(&grads, 0.0005, 0.08, 40_000);
            }
        }

        // Evaluate final PSNR / SSIM on first target view
        let eval = &targets[0];
        let (rendered, _, _) = self.render_and_backward(&eval.intrinsics, &eval.world_to_cam, None);
        let (psnr_db, ssim_approx) = compute_psnr_ssim(&rendered, eval.target_image);

        Ok(SplatTrainingMetrics {
            initial_splats,
            final_splats: self.splats.len(),
            final_loss: last_loss,
            psnr_db,
            ssim_approx,
        })
    }

    pub fn densify_and_prune(
        &mut self,
        grads: &[[f32; 10]],
        grad_thresh: f32,
        scale_thresh: f32,
        max_splats: usize,
    ) {
        let mut next = Vec::with_capacity(self.splats.len());
        for (i, s) in self.splats.iter().enumerate() {
            if s.opacity() < 0.005 {
                continue; // prune transparent floaters
            }
            let g_norm = grads
                .get(i)
                .map(|g| (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt())
                .unwrap_or(0.0);
            let max_s = s.linear_scale().max_element();
            if g_norm > grad_thresh && next.len() + 2 < max_splats {
                if max_s > scale_thresh {
                    // Split oversized Gaussian into two shifted smaller Gaussians
                    let shift = max_s * 0.35;
                    let mut a = s.clone();
                    let mut b = s.clone();
                    let shrink = (max_s / 1.6).max(1e-4).ln();
                    a.log_scale = [shrink, shrink, shrink];
                    b.log_scale = [shrink, shrink, shrink];
                    a.position[0] += shift;
                    b.position[0] -= shift;
                    next.push(a);
                    next.push(b);
                } else {
                    // Clone under-reconstructed Gaussian
                    next.push(s.clone());
                    next.push(s.clone());
                }
            } else {
                next.push(s.clone());
            }
        }
        if !next.is_empty() {
            self.splats = next;
        }
    }

    /// Serialize Gaussians to standard 3DGS PLY binary/ASCII format.
    pub fn to_ply_bytes(&self) -> Vec<u8> {
        let mut s = format!(
            "ply\nformat ascii 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty float f_dc_0\nproperty float f_dc_1\nproperty float f_dc_2\nproperty float opacity\nproperty float scale_0\nproperty float scale_1\nproperty float scale_2\nproperty float rot_0\nproperty float rot_1\nproperty float rot_2\nproperty float rot_3\nend_header\n",
            self.splats.len()
        );
        for g in &self.splats {
            s.push_str(&format!(
                "{} {} {} 0 0 1 {} {} {} {} {} {} {} {} {} {} {}\n",
                g.position[0],
                g.position[1],
                g.position[2],
                g.sh_dc[0],
                g.sh_dc[1],
                g.sh_dc[2],
                g.opacity_logit,
                g.log_scale[0],
                g.log_scale[1],
                g.log_scale[2],
                g.rotation[3],
                g.rotation[0],
                g.rotation[1],
                g.rotation[2] // WXYZ in 3DGS PLY
            ));
        }
        s.into_bytes()
    }

    /// Serialize Gaussians to Niantic compressed `.spz` format using the `spz` crate.
    pub fn to_spz_bytes(&self) -> ArResult<Vec<u8>> {
        let mut positions = Vec::with_capacity(self.splats.len() * 3);
        let mut scales = Vec::with_capacity(self.splats.len() * 3);
        let mut rotations = Vec::with_capacity(self.splats.len() * 4);
        let mut alphas = Vec::with_capacity(self.splats.len());
        let mut colors = Vec::with_capacity(self.splats.len() * 3);

        for g in &self.splats {
            positions.extend_from_slice(&g.position);
            scales.extend_from_slice(&g.log_scale);
            rotations.extend_from_slice(&g.rotation);
            alphas.push(g.opacity_logit);
            colors.extend_from_slice(&g.sh_dc);
        }

        let spz_cloud = spz::GaussianSplat {
            num_points: self.splats.len() as i32,
            spherical_harmonics_degree: 0,
            antialiased: false,
            positions,
            scales,
            rotations,
            alphas,
            colors,
            spherical_harmonics: Vec::new(),
        };
        spz_cloud
            .serialize_as_packed_bytes(&spz::PackOptions::default())
            .map_err(|e| ArError::Processing(format!("SPZ serialization failed: {e}")))
    }

    pub fn from_spz_bytes(bytes: &[u8]) -> ArResult<Self> {
        let packed = spz::GaussianSplat::load_packed(bytes)
            .map_err(|e| ArError::UnsupportedMediaType(format!("SPZ unpack failed: {e}")))?;
        let spz_cloud =
            spz::GaussianSplat::new_from_packed_gaussians(&packed, &spz::UnpackOptions::default())
                .map_err(|e| ArError::UnsupportedMediaType(format!("SPZ decode failed: {e}")))?;
        let n = spz_cloud.num_points.max(0) as usize;
        let mut splats = Vec::with_capacity(n);
        for i in 0..n {
            splats.push(GaussianPrimitive {
                position: [
                    spz_cloud.positions[i * 3],
                    spz_cloud.positions[i * 3 + 1],
                    spz_cloud.positions[i * 3 + 2],
                ],
                log_scale: [
                    spz_cloud.scales[i * 3],
                    spz_cloud.scales[i * 3 + 1],
                    spz_cloud.scales[i * 3 + 2],
                ],
                rotation: [
                    spz_cloud.rotations[i * 4],
                    spz_cloud.rotations[i * 4 + 1],
                    spz_cloud.rotations[i * 4 + 2],
                    spz_cloud.rotations[i * 4 + 3],
                ],
                opacity_logit: spz_cloud.alphas[i],
                sh_dc: [
                    spz_cloud.colors[i * 3],
                    spz_cloud.colors[i * 3 + 1],
                    spz_cloud.colors[i * 3 + 2],
                ],
                sh_rest: Vec::new(),
            });
        }
        Ok(Self {
            splats,
            sh_degree: spz_cloud.spherical_harmonics_degree as u8,
        })
    }
}

fn compute_psnr_ssim(rendered: &[[f32; 3]], tgt: &RgbaImage) -> (f32, f32) {
    let n = rendered
        .len()
        .min((tgt.width() * tgt.height()) as usize)
        .max(1);
    let mut mse = 0.0_f64;
    let mut mu_x = 0.0_f64;
    let mut mu_y = 0.0_f64;
    for (i, rgb) in rendered.iter().take(n).enumerate() {
        let px = (i as u32) % tgt.width();
        let py = (i as u32) / tgt.width();
        let p = tgt.get_pixel(px, py);
        let tr = p[0] as f64 / 255.0;
        let tg = p[1] as f64 / 255.0;
        let tb = p[2] as f64 / 255.0;
        mse += ((rgb[0] as f64 - tr).powi(2)
            + (rgb[1] as f64 - tg).powi(2)
            + (rgb[2] as f64 - tb).powi(2))
            / 3.0;
        mu_x += (rgb[0] as f64 + rgb[1] as f64 + rgb[2] as f64) / 3.0;
        mu_y += (tr + tg + tb) / 3.0;
    }
    mse /= n as f64;
    mu_x /= n as f64;
    mu_y /= n as f64;
    let psnr = if mse <= 1e-10 {
        60.0
    } else {
        (-10.0 * mse.log10()) as f32
    };
    let mut var_x = 0.0_f64;
    let mut var_y = 0.0_f64;
    let mut cov = 0.0_f64;
    for (i, rgb) in rendered.iter().take(n).enumerate() {
        let px = (i as u32) % tgt.width();
        let py = (i as u32) / tgt.width();
        let p = tgt.get_pixel(px, py);
        let gx = (rgb[0] as f64 + rgb[1] as f64 + rgb[2] as f64) / 3.0 - mu_x;
        let gy = (p[0] as f64 + p[1] as f64 + p[2] as f64) / (3.0 * 255.0) - mu_y;
        var_x += gx * gx;
        var_y += gy * gy;
        cov += gx * gy;
    }
    var_x /= n as f64;
    var_y /= n as f64;
    cov /= n as f64;
    let c1 = 0.01_f64.powi(2);
    let c2 = 0.03_f64.powi(2);
    let ssim = (((2.0 * mu_x * mu_y + c1) * (2.0 * cov + c2))
        / ((mu_x * mu_x + mu_y * mu_y + c1) * (var_x + var_y + c2))) as f32;
    (psnr, ssim.clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn splat_init_train_and_spz_roundtrip() {
        let pts = vec![
            SparsePoint {
                position: [0.0, 0.0, -2.0],
                color_rgb: [220, 60, 40],
                track_len: 2,
                error_px: 0.3,
            },
            SparsePoint {
                position: [0.2, 0.1, -2.1],
                color_rgb: [40, 180, 90],
                track_len: 2,
                error_px: 0.4,
            },
            SparsePoint {
                position: [-0.2, -0.1, -1.9],
                color_rgb: [60, 90, 230],
                track_len: 2,
                error_px: 0.2,
            },
        ];
        let mut cloud = GaussianSplatCloud::from_sparse_points(&pts).unwrap();
        let cam = CameraIntrinsics::from_fov(64, 64, 60.0);
        let target_img = RgbaImage::from_pixel(64, 64, Rgba([180, 80, 60, 255]));
        let metrics = cloud
            .train(
                &[SplatCameraTarget {
                    intrinsics: cam,
                    world_to_cam: Se3::identity(),
                    target_image: &target_img,
                }],
                &SplatTrainConfig {
                    iterations: 4,
                    densify_interval: 2,
                    render_width: 32,
                    render_height: 32,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(metrics.final_splats >= 1);

        let ply = cloud.to_ply_bytes();
        assert!(ply.starts_with(b"ply\n"));
        let spz_bytes = cloud.to_spz_bytes().unwrap();
        let reloaded = GaussianSplatCloud::from_spz_bytes(&spz_bytes).unwrap();
        assert_eq!(reloaded.splats.len(), cloud.splats.len());
    }
}
