use ar_core::{ArError, ArResult};
use ar_mesh::{MeshData, MeshVertex, extract_isosurface, simplify_qem};
use ar_sfm::{InputView, SfmReconstruction};
use glam::Vec3;
use image::GenericImageView;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DensePoint {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color_rgb: [u8; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DenseReconstruction {
    pub points: Vec<DensePoint>,
    pub mesh: MeshData,
}

/// PatchMatch-inspired plane-sweep Multi-View Stereo + depth fusion + voxel SDF Marching Cubes meshing.
pub fn run_dense_mvs(
    views: &[InputView],
    sfm: &SfmReconstruction,
    voxel_res: usize,
) -> ArResult<DenseReconstruction> {
    if sfm.cameras.len() < 2 || sfm.points.is_empty() {
        return Err(ArError::NumericalDegeneracy(
            "dense MVS requires >= 2 registered SfM cameras and non-empty sparse points"
                .to_string(),
        ));
    }

    // Estimate scene depth bounds from sparse point cloud
    let mut min_b = Vec3::splat(f32::INFINITY);
    let mut max_b = Vec3::splat(f32::NEG_INFINITY);
    for p in &sfm.points {
        let v = Vec3::from(p.position);
        min_b = min_b.min(v);
        max_b = max_b.max(v);
    }
    let pad = ((max_b - min_b).length() * 0.2).max(0.25);
    min_b -= Vec3::splat(pad);
    max_b += Vec3::splat(pad);

    // Build dense depth hypotheses per registered camera using ZNCC photometric matching
    let view_by_id: std::collections::HashMap<usize, &InputView> =
        views.iter().map(|v| (v.id, v)).collect();

    let mut dense_pts: Vec<DensePoint> = sfm
        .points
        .iter()
        .map(|p| DensePoint {
            position: p.position,
            normal: [0.0, 1.0, 0.0],
            color_rgb: p.color_rgb,
        })
        .collect();

    let n_cams = sfm.cameras.len();
    for ci in 0..n_cams {
        let ref_cam = &sfm.cameras[ci];
        let nbr_cam = &sfm.cameras[(ci + 1) % n_cams];
        let Some(ref_view) = view_by_id.get(&ref_cam.view_id) else {
            continue;
        };
        let Some(nbr_view) = view_by_id.get(&nbr_cam.view_id) else {
            continue;
        };

        let rel_pose = nbr_cam.world_to_cam.compose(ref_cam.world_to_cam.inverse());
        let step = (ref_view.gray.width / 24).max(4);
        let z_min = 0.4_f32;
        let z_max = (max_b - min_b).length().max(4.0) * 1.5;
        let n_depths = 24_usize;

        let xs: Vec<u32> = (8..ref_view.gray.width.saturating_sub(8))
            .step_by(step as usize)
            .collect();
        let cam_pts: Vec<DensePoint> = xs
            .par_iter()
            .flat_map(|&x| {
                let mut local = Vec::new();
                for y in (8..ref_view.gray.height.saturating_sub(8)).step_by(step as usize) {
                    let ray = ref_cam.intrinsics.unproject_pixel(x as f64, y as f64);
                    let mut best_zncc = 0.65_f32;
                    let mut best_z = 0.0_f32;
                    for di in 0..n_depths {
                        let z = z_min + (z_max - z_min) * (di as f32 / (n_depths - 1) as f32);
                        let p_ref = ray * z;
                        let p_nbr = rel_pose.transform_point(p_ref);
                        if let Some(uv_nbr) = nbr_cam.intrinsics.project_cv(p_nbr)
                            && uv_nbr.x >= 4.0
                            && uv_nbr.y >= 4.0
                            && uv_nbr.x < nbr_view.gray.width as f32 - 4.0
                            && uv_nbr.y < nbr_view.gray.height as f32 - 4.0
                        {
                            let score = patch_zncc(
                                &ref_view.gray,
                                x as f32,
                                y as f32,
                                &nbr_view.gray,
                                uv_nbr.x,
                                uv_nbr.y,
                                2,
                            );
                            if score > best_zncc {
                                best_zncc = score;
                                best_z = z;
                            }
                        }
                    }
                    if best_z > 0.0 {
                        let p_ref = ray * best_z;
                        let p_world = ref_cam.world_to_cam.inverse().transform_point(p_ref);
                        let px = ref_view.image.get_pixel(x, y);
                        local.push(DensePoint {
                            position: p_world.to_array(),
                            normal: (ref_cam.world_to_cam.rotation.inverse().rotate_point(-ray))
                                .normalize()
                                .to_array(),
                            color_rgb: [px[0], px[1], px[2]],
                        });
                    }
                }
                local
            })
            .collect();

        dense_pts.extend(cam_pts);
    }

    // Statistical outlier removal based on distance to centroid
    let centroid = dense_pts
        .iter()
        .map(|p| Vec3::from(p.position))
        .fold(Vec3::ZERO, |a, b| a + b)
        / dense_pts.len().max(1) as f32;
    let mut dists: Vec<f32> = dense_pts
        .iter()
        .map(|p| (Vec3::from(p.position) - centroid).length())
        .collect();
    dists.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let cutoff_idx = ((dists.len() as f32 * 0.92) as usize).min(dists.len().saturating_sub(1));
    let cutoff = dists[cutoff_idx].max(0.5);
    dense_pts.retain(|p| (Vec3::from(p.position) - centroid).length() <= cutoff * 1.15);

    // Recompute tight bounds and extract smoothed Poisson-inspired RBF/SDF surface via Marching Cubes
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    for p in &dense_pts {
        let v = Vec3::from(p.position);
        bmin = bmin.min(v);
        bmax = bmax.max(v);
    }
    let ext = (bmax - bmin).max(Vec3::splat(0.2));
    bmin -= ext * 0.15;
    bmax += ext * 0.15;

    let res = voxel_res.clamp(20, 64);
    let field = PointCloudSdfField {
        res,
        bmin,
        bmax,
        points: &dense_pts,
        iso_radius: ((bmax - bmin).max_element() / res as f32) * 1.65,
    };
    let (iso_verts, iso_indices) = extract_isosurface(res, 0.0, |x, y, z| field.eval(x, y, z));

    let mut mesh = MeshData::new("mvs_reconstructed_surface");
    let inv_res = 1.0 / res as f32;
    let span = bmax - bmin;
    for v in &iso_verts {
        let pos = bmin
            + Vec3::new(
                v[0] * inv_res * span.x,
                v[1] * inv_res * span.y,
                v[2] * inv_res * span.z,
            );
        let col = nearest_point_color(&dense_pts, pos);
        mesh.vertices.push(MeshVertex {
            position: pos.to_array(),
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            color: [
                col[0] as f32 / 255.0,
                col[1] as f32 / 255.0,
                col[2] as f32 / 255.0,
                1.0,
            ],
            tangent: [1.0, 0.0, 0.0, 1.0],
        });
    }
    mesh.indices = iso_indices;
    if !mesh.vertices.is_empty() && !mesh.indices.is_empty() {
        mesh.deduplicate_vertices(1e-4);
        mesh.normalize_to_unit_y_up(1.0);
        mesh.compute_normals();
        if mesh.indices.len() / 3 > 12_000 {
            mesh = simplify_qem(&mesh, 12_000);
        }
    }

    Ok(DenseReconstruction {
        points: dense_pts,
        mesh,
    })
}

fn patch_zncc(
    a: &ar_vision::GrayImageF32,
    ax: f32,
    ay: f32,
    b: &ar_vision::GrayImageF32,
    bx: f32,
    by: f32,
    radius: i32,
) -> f32 {
    let mut va = Vec::with_capacity(25);
    let mut vb = Vec::with_capacity(25);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            va.push(a.sample_bilinear(ax + dx as f32, ay + dy as f32));
            vb.push(b.sample_bilinear(bx + dx as f32, by + dy as f32));
        }
    }
    let n = va.len() as f32;
    let ma = va.iter().sum::<f32>() / n;
    let mb = vb.iter().sum::<f32>() / n;
    let mut num = 0.0_f32;
    let mut da = 0.0_f32;
    let mut db = 0.0_f32;
    for (&x, &y) in va.iter().zip(vb.iter()) {
        let xa = x - ma;
        let yb = y - mb;
        num += xa * yb;
        da += xa * xa;
        db += yb * yb;
    }
    let denom = (da * db).sqrt();
    if denom < 1e-6 { 0.0 } else { num / denom }
}

struct PointCloudSdfField<'a> {
    res: usize,
    bmin: Vec3,
    bmax: Vec3,
    points: &'a [DensePoint],
    iso_radius: f32,
}

impl PointCloudSdfField<'_> {
    fn eval(&self, x: f32, y: f32, z: f32) -> f32 {
        let inv = 1.0 / self.res as f32;
        let span = self.bmax - self.bmin;
        let p = self.bmin + Vec3::new(x * inv * span.x, y * inv * span.y, z * inv * span.z);
        let mut min_d2 = f32::INFINITY;
        for pt in self.points {
            let d2 = (Vec3::from(pt.position) - p).length_squared();
            if d2 < min_d2 {
                min_d2 = d2;
            }
        }
        // Positive inside surface ball envelope, negative outside
        self.iso_radius - min_d2.sqrt()
    }
}

fn nearest_point_color(pts: &[DensePoint], p: Vec3) -> [u8; 3] {
    pts.iter()
        .min_by(|a, b| {
            let da = (Vec3::from(a.position) - p).length_squared();
            let db = (Vec3::from(b.position) - p).length_squared();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|pt| pt.color_rgb)
        .unwrap_or([200, 200, 200])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_camera::CameraIntrinsics;
    use ar_math::Se3;
    use ar_sfm::{RegisteredCamera, SparsePoint};
    use ar_vision::GrayImageF32;
    use image::{DynamicImage, Rgb, RgbImage};

    #[test]
    fn dense_mvs_validates_inputs_and_extracts_surface_mesh() {
        let empty = SfmReconstruction {
            cameras: vec![],
            points: vec![],
            quality_reports: vec![],
            mean_reprojection_error_px: 0.0,
            diagnostics: vec![],
        };
        assert!(run_dense_mvs(&[], &empty, 20).is_err());

        let intrinsics = CameraIntrinsics::from_fov(64, 48, 60.0);
        let mk_view = |id: usize, shift: u32| {
            let rgb = RgbImage::from_fn(64, 48, |x, y| {
                let b = ((x + shift) / 6 + y / 6) % 2 == 0;
                if b {
                    Rgb([220, 140, 90])
                } else {
                    Rgb([40, 50, 70])
                }
            });
            let dyn_img = DynamicImage::ImageRgb8(rgb);
            let gray = GrayImageF32::from_dynamic(&dyn_img);
            InputView {
                id,
                image: dyn_img,
                gray,
                intrinsics,
            }
        };

        let views = vec![mk_view(0, 0), mk_view(1, 3)];
        let pts: Vec<SparsePoint> = (0..12)
            .map(|i| SparsePoint {
                position: [
                    ((i % 4) as f32 - 1.5) * 0.2,
                    ((i / 4) as f32 - 1.0) * 0.2,
                    2.0,
                ],
                color_rgb: [200, 120, 80],
                track_len: 2,
                error_px: 0.5,
            })
            .collect();
        let sfm = SfmReconstruction {
            cameras: vec![
                RegisteredCamera {
                    view_id: 0,
                    intrinsics,
                    world_to_cam: Se3::identity(),
                },
                RegisteredCamera {
                    view_id: 1,
                    intrinsics,
                    world_to_cam: Se3::new(ar_math::So3::identity(), Vec3::new(-0.15, 0.0, 0.0)),
                },
            ],
            points: pts,
            quality_reports: vec![],
            mean_reprojection_error_px: 0.5,
            diagnostics: vec![],
        };

        let dense = run_dense_mvs(&views, &sfm, 20).unwrap();
        assert!(!dense.points.is_empty());
        assert!(!dense.mesh.vertices.is_empty());
        assert!(!dense.mesh.indices.is_empty());
    }
}
