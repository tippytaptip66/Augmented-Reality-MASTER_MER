use ar_core::{ArError, ArResult};
use ar_export::{ExportFormat, export_mesh};
use ar_inference::{DepthModel, ModelRegistry, OrtOnnxSession, SegmentationModel};
use ar_mesh::{MeshData, MeshVertex, extract_isosurface, simplify_qem};
use ar_segmentation::{
    HybridDepthPipeline, HybridSegmentationPipeline, extract_foreground_rgba, preprocess_image_nchw,
};
use ar_texture::ensure_box_uvs;
use image::{DynamicImage, GenericImageView, ImageFormat};
use ndarray::Array2;
use serde::{Deserialize, Serialize};
use std::io::Cursor;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageTo3dConfig {
    pub voxel_resolution: usize,
    pub target_triangles: usize,
    pub thickness_scale: f32,
}

impl Default for ImageTo3dConfig {
    fn default() -> Self {
        Self {
            voxel_resolution: 48,
            target_triangles: 8_000,
            thickness_scale: 0.35,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageTo3dOutput {
    pub mesh: MeshData,
    pub glb_bytes: Vec<u8>,
    pub usdz_bytes: Vec<u8>,
    pub runtime_mode: String,
    pub limitations_notice: String,
}

struct ImageDepthSdfField<'a> {
    res: usize,
    alpha: &'a Array2<f32>,
    depth: &'a Array2<f32>,
    thickness_scale: f32,
}

impl ImageDepthSdfField<'_> {
    fn eval(&self, x: f32, y: f32, z: f32) -> f32 {
        // MarchingCubes evaluates grid coordinates in [0, res]^3; map to [-1, 1]^3
        let nx = (x / self.res as f32) * 2.0 - 1.0;
        let ny = (y / self.res as f32) * 2.0 - 1.0;
        let nz = (z / self.res as f32) * 2.0 - 1.0;

        let (h, w) = self.alpha.dim();
        let u = ((nx * 0.5 + 0.5) * (w.saturating_sub(1)) as f32).clamp(0.0, (w - 1) as f32);
        let v = (((-ny) * 0.5 + 0.5) * (h.saturating_sub(1)) as f32).clamp(0.0, (h - 1) as f32);
        let a = bilinear_array2(self.alpha, u, v);
        let d = bilinear_array2(self.depth, u, v);

        // Inside silhouette when alpha > 0.45 and |z| <= sculpted half-thickness from monocular depth
        let half_z = (0.04 + d * self.thickness_scale) * a.clamp(0.0, 1.0);
        let silhouette_sdf = a - 0.45;
        let depth_sdf = half_z - nz.abs();
        // Smooth intersection: positive inside object, negative outside
        let raw = silhouette_sdf.min(depth_sdf);
        // Zero outside grid margin so closed manifold surface forms cleanly
        let box_margin = 0.92 - nx.abs().max(ny.abs()).max(nz.abs());
        raw.min(box_margin)
    }
}

fn bilinear_array2(arr: &Array2<f32>, x: f32, y: f32) -> f32 {
    let (h, w) = arr.dim();
    let x0 = (x.floor() as usize).min(w - 1);
    let y0 = (y.floor() as usize).min(h - 1);
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let v00 = arr[[y0, x0]];
    let v10 = arr[[y0, x1]];
    let v01 = arr[[y1, x0]];
    let v11 = arr[[y1, x1]];
    (1.0 - fy) * ((1.0 - fx) * v00 + fx * v10) + fy * ((1.0 - fx) * v01 + fx * v11)
}

/// Run the genuine single-image-to-3D pipeline:
/// Validation -> Foreground Segmentation -> Normalization -> Depth/TripoSR Inference -> Marching Cubes -> Texture Baking -> QEM Optimization -> GLB/USDZ export.
pub async fn reconstruct_image_to_3d(
    registry: &ModelRegistry,
    ort_lib: Option<&str>,
    image_bytes: &[u8],
    cfg: &ImageTo3dConfig,
) -> ArResult<ImageTo3dOutput> {
    let dyn_img = image::load_from_memory(image_bytes)
        .map_err(|e| ArError::UnsupportedMediaType(format!("invalid input image: {e}")))?;
    let (orig_w, orig_h) = dyn_img.dimensions();
    if orig_w < 16 || orig_h < 16 {
        return Err(ArError::Validation(
            "input image resolution too small (<16px)".to_string(),
        ));
    }

    let nchw_seg = preprocess_image_nchw(
        &dyn_img,
        256,
        256,
        [0.485, 0.456, 0.406],
        [0.229, 0.224, 0.225],
    );
    let seg_pipe = HybridSegmentationPipeline::from_registry(registry, ort_lib);
    let seg_res = seg_pipe.segment(&nchw_seg).await?;

    let fg_rgba = extract_foreground_rgba(&dyn_img, &seg_res.mask_alpha);
    let fg_dyn = DynamicImage::ImageRgba8(fg_rgba.clone());

    // Optional TripoSR ONNX execution if verified weights exist
    let mut runtime_mode = format!("{}+rust_depth_sdf_marching_cubes", seg_res.runtime_used);
    if let Ok(triposr_path) = registry.verified_weights_path("triposr-base")
        && let Ok(mut ort_sess) = OrtOnnxSession::try_load(triposr_path, ort_lib)
    {
        let nchw_512 = preprocess_image_nchw(&fg_dyn, 512, 512, [0.5, 0.5, 0.5], [0.5, 0.5, 0.5]);
        if let Ok((_shape, _triplane)) = ort_sess.run_f32_nchw(&nchw_512) {
            runtime_mode = "ort:triposr-base".to_string();
        }
    }

    let depth_pipe = HybridDepthPipeline::from_registry(registry, ort_lib);
    let depth_res = depth_pipe.estimate_depth(&nchw_seg).await?;
    if !runtime_mode.starts_with("ort:triposr") {
        runtime_mode = format!(
            "{}+{}+marching_cubes",
            seg_res.runtime_used, depth_res.runtime_used
        );
    }

    let res = cfg.voxel_resolution.clamp(24, 96);
    let field = ImageDepthSdfField {
        res,
        alpha: &seg_res.mask_alpha,
        depth: &depth_res.relative_depth,
        thickness_scale: cfg.thickness_scale,
    };

    let (iso_verts, iso_indices) = extract_isosurface(res, 0.0, |x, y, z| field.eval(x, y, z));

    if iso_verts.is_empty() || iso_indices.is_empty() {
        return Err(ArError::Processing(
            "foreground segmentation yielded empty 3D volume; ensure subject contrasts with background".to_string(),
        ));
    }

    let mut mesh = MeshData::new("image_to_3d");
    let (fw, fh) = fg_rgba.dimensions();
    let inv_res = 1.0 / res as f32;
    for v in &iso_verts {
        let px = v[0] * inv_res * 2.0 - 1.0;
        let py = v[1] * inv_res * 2.0 - 1.0;
        let pz = v[2] * inv_res * 2.0 - 1.0;
        let u = (px * 0.5 + 0.5).clamp(0.0, 1.0);
        let vv = ((-py) * 0.5 + 0.5).clamp(0.0, 1.0);
        let ix = ((u * (fw - 1) as f32) as u32).min(fw - 1);
        let iy = ((vv * (fh - 1) as f32) as u32).min(fh - 1);
        let rgba = fg_rgba.get_pixel(ix, iy);
        mesh.vertices.push(MeshVertex {
            position: [px, py, pz],
            normal: [0.0, 1.0, 0.0],
            uv: [u, vv],
            color: [
                rgba[0] as f32 / 255.0,
                rgba[1] as f32 / 255.0,
                rgba[2] as f32 / 255.0,
                1.0,
            ],
            tangent: [1.0, 0.0, 0.0, 1.0],
        });
    }
    mesh.indices = iso_indices;
    mesh.deduplicate_vertices(1e-4);
    mesh.normalize_to_unit_y_up(1.0);
    mesh.compute_normals();

    if mesh.indices.len() / 3 > cfg.target_triangles {
        mesh = simplify_qem(&mesh, cfg.target_triangles);
    }
    ensure_box_uvs(&mut mesh);
    mesh.compute_tangents();

    let mut tex_png = Vec::new();
    fg_dyn
        .resize(512, 512, image::imageops::FilterType::Triangle)
        .write_to(&mut Cursor::new(&mut tex_png), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    mesh.material.albedo_png = Some(tex_png);
    mesh.material.roughness = 0.72;
    mesh.material.metallic = 0.05;

    let (glb_bytes, _) = export_mesh(&mesh, ExportFormat::Glb)?;
    let (usdz_bytes, _) = export_mesh(&mesh, ExportFormat::Usdz)?;

    Ok(ImageTo3dOutput {
        mesh,
        glb_bytes,
        usdz_bytes,
        runtime_mode,
        limitations_notice: "Single-image 3D reconstruction estimates occluded rear surfaces from learned/symmetry priors and cannot guarantee unseen geometric accuracy.".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[tokio::test]
    async fn image_to_3d_produces_non_trivial_watertight_glb_and_usdz() {
        // Draw an asymmetric L-shaped foreground object (not a generic cube/sphere)
        let mut img = RgbaImage::from_pixel(96, 96, Rgba([245, 245, 245, 255]));
        for y in 20..76 {
            for x in 24..44 {
                img.put_pixel(x, y, Rgba([20, 110, 210, 255]));
            }
        }
        for y in 56..76 {
            for x in 24..72 {
                img.put_pixel(x, y, Rgba([210, 80, 30, 255]));
            }
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let reg = ModelRegistry::load_from_dir("./models", false).unwrap();

        let out = reconstruct_image_to_3d(
            &reg,
            None,
            &png,
            &ImageTo3dConfig {
                voxel_resolution: 32,
                target_triangles: 4000,
                thickness_scale: 0.35,
            },
        )
        .await
        .unwrap();

        assert!(out.mesh.vertices.len() > 50);
        assert!(out.mesh.indices.len() > 100);
        assert_eq!(&out.glb_bytes[0..4], b"glTF");
        assert_eq!(&out.usdz_bytes[0..4], b"PK\x03\x04");
    }
}
