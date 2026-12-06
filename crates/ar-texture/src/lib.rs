use ar_camera::CameraIntrinsics;
use ar_core::{ArError, ArResult};
use ar_math::Se3;
use ar_mesh::MeshData;
use glam::Vec3;
use image::{DynamicImage, GenericImageView, ImageBuffer, ImageFormat, Rgba, RgbaImage};
use rayon::prelude::*;
use std::io::Cursor;

/// Generate planar/box UV parameterization if a mesh lacks UVs.
pub fn ensure_box_uvs(mesh: &mut MeshData) {
    if mesh
        .vertices
        .iter()
        .any(|v| v.uv[0].abs() > 1e-6 || v.uv[1].abs() > 1e-6)
    {
        return;
    }
    let bb = mesh.bounds();
    let min = Vec3::from(bb.min);
    let ext = (Vec3::from(bb.max) - min).max(Vec3::splat(1e-4));
    for v in &mut mesh.vertices {
        let p = (Vec3::from(v.position) - min) / ext;
        let n = Vec3::from(v.normal).abs();
        v.uv = if n.y >= n.x && n.y >= n.z {
            [p.x, p.z]
        } else if n.x >= n.y && n.x >= n.z {
            [p.z, p.y]
        } else {
            [p.x, p.y]
        };
    }
}

/// Generate a tangent-space normal map from an albedo/height image using Sobel derivatives.
pub fn synthesize_normal_map_png(albedo_bytes: &[u8], strength: f32) -> ArResult<Vec<u8>> {
    let img = image::load_from_memory(albedo_bytes)
        .map_err(|e| ArError::UnsupportedMediaType(e.to_string()))?
        .to_luma8();
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(w, h);
    let sample = |x: i32, y: i32| -> f32 {
        let cx = x.clamp(0, w as i32 - 1) as u32;
        let cy = y.clamp(0, h as i32 - 1) as u32;
        img.get_pixel(cx, cy)[0] as f32 / 255.0
    };
    for y in 0..h {
        for x in 0..w {
            let xi = x as i32;
            let yi = y as i32;
            let dx = (sample(xi + 1, yi) - sample(xi - 1, yi)) * strength;
            let dy = (sample(xi, yi + 1) - sample(xi, yi - 1)) * strength;
            let n = Vec3::new(-dx, -dy, 1.0).normalize();
            out.put_pixel(
                x,
                y,
                Rgba([
                    ((n.x * 0.5 + 0.5) * 255.0) as u8,
                    ((n.y * 0.5 + 0.5) * 255.0) as u8,
                    ((n.z * 0.5 + 0.5) * 255.0) as u8,
                    255,
                ]),
            );
        }
    }
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(out)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    Ok(png)
}

pub struct PosedView<'a> {
    pub intrinsics: CameraIntrinsics,
    pub world_to_cam: Se3,
    pub image: &'a RgbaImage,
}

/// Bake a multi-view albedo PNG texture onto a UV-mapped mesh by projecting surface points into posed cameras.
pub fn bake_multiview_texture(
    mesh: &mut MeshData,
    views: &[PosedView<'_>],
    tex_size: u32,
) -> ArResult<Vec<u8>> {
    ensure_box_uvs(mesh);
    if views.is_empty() {
        return Err(ArError::Validation(
            "at least one view is required to bake textures".to_string(),
        ));
    }
    let size = tex_size.clamp(64, 2048);
    let mut accum_r = vec![0.0_f32; (size * size) as usize];
    let mut accum_g = vec![0.0_f32; (size * size) as usize];
    let mut accum_b = vec![0.0_f32; (size * size) as usize];
    let mut accum_w = vec![0.0_f32; (size * size) as usize];

    let cam_forwards: Vec<Vec3> = views
        .iter()
        .map(|v| {
            v.world_to_cam
                .rotation
                .inverse()
                .rotate_point(Vec3::Z)
                .normalize()
        })
        .collect();

    // Sample surface triangles into UV texels
    let tri_results: Vec<Vec<(usize, f32, f32, f32, f32)>> = mesh
        .indices
        .par_chunks_exact(3)
        .map(|tri| {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let p0 = Vec3::from(v0.position);
            let p1 = Vec3::from(v1.position);
            let p2 = Vec3::from(v2.position);
            let n0 = Vec3::from(v0.normal);
            let n1 = Vec3::from(v1.normal);
            let n2 = Vec3::from(v2.normal);
            let uv0 = glam::Vec2::from(v0.uv) * size as f32;
            let uv1 = glam::Vec2::from(v1.uv) * size as f32;
            let uv2 = glam::Vec2::from(v2.uv) * size as f32;

            let min_x = uv0.x.min(uv1.x).min(uv2.x).floor().max(0.0) as u32;
            let max_x = uv0.x.max(uv1.x).max(uv2.x).ceil().min((size - 1) as f32) as u32;
            let min_y = uv0.y.min(uv1.y).min(uv2.y).floor().max(0.0) as u32;
            let max_y = uv0.y.max(uv1.y).max(uv2.y).ceil().min((size - 1) as f32) as u32;
            let area = edge_fn(uv0, uv1, uv2);
            if area.abs() < 1e-4 {
                return Vec::new();
            }

            let mut samples = Vec::new();
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let p = glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = edge_fn(uv1, uv2, p) / area;
                    let w1 = edge_fn(uv2, uv0, p) / area;
                    let w2 = edge_fn(uv0, uv1, p) / area;
                    if w0 >= -0.02 && w1 >= -0.02 && w2 >= -0.02 {
                        let world_p = p0 * w0 + p1 * w1 + p2 * w2;
                        let world_n = (n0 * w0 + n1 * w1 + n2 * w2).normalize_or(Vec3::Y);
                        let mut cr = 0.0_f32;
                        let mut cg = 0.0_f32;
                        let mut cb = 0.0_f32;
                        let mut cw = 0.0_f32;
                        for (vi, view) in views.iter().enumerate() {
                            let p_cam = view.world_to_cam.transform_point(world_p);
                            if let Some(px) = view.intrinsics.project_cv(p_cam)
                                && px.x >= 0.0
                                && px.y >= 0.0
                                && px.x < view.image.width() as f32
                                && px.y < view.image.height() as f32
                            {
                                let view_dot = (-world_n.dot(cam_forwards[vi])).max(0.05);
                                let rgb = view.image.get_pixel(px.x as u32, px.y as u32);
                                cr += rgb[0] as f32 * view_dot;
                                cg += rgb[1] as f32 * view_dot;
                                cb += rgb[2] as f32 * view_dot;
                                cw += view_dot;
                            }
                        }
                        if cw > 0.0 {
                            samples.push(((y * size + x) as usize, cr, cg, cb, cw));
                        }
                    }
                }
            }
            samples
        })
        .collect();

    for chunk in tri_results {
        for (idx, r, g, b, w) in chunk {
            accum_r[idx] += r;
            accum_g[idx] += g;
            accum_b[idx] += b;
            accum_w[idx] += w;
        }
    }

    let mut out: RgbaImage = ImageBuffer::from_pixel(size, size, Rgba([180, 185, 195, 255]));
    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) as usize;
            if accum_w[idx] > 0.0 {
                let w = accum_w[idx];
                out.put_pixel(
                    x,
                    y,
                    Rgba([
                        (accum_r[idx] / w).clamp(0.0, 255.0) as u8,
                        (accum_g[idx] / w).clamp(0.0, 255.0) as u8,
                        (accum_b[idx] / w).clamp(0.0, 255.0) as u8,
                        255,
                    ]),
                );
            }
        }
    }

    let mut png = Vec::new();
    DynamicImage::ImageRgba8(out)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    mesh.material.albedo_png = Some(png.clone());
    Ok(png)
}

#[inline]
fn edge_fn(a: glam::Vec2, b: glam::Vec2, c: glam::Vec2) -> f32 {
    (c.x - a.x) * (b.y - a.y) - (c.y - a.y) * (b.x - a.x)
}

/// Resize an image to mobile WebAR texture dimensions (max 1024x1024) and re-encode as PNG.
pub fn optimize_texture_png(bytes: &[u8], max_dim: u32) -> ArResult<Vec<u8>> {
    let img =
        image::load_from_memory(bytes).map_err(|e| ArError::UnsupportedMediaType(e.to_string()))?;
    let (w, h) = img.dimensions();
    let scaled = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let mut out = Vec::new();
    scaled
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_map_and_texture_resize_succeed() {
        let img = RgbaImage::from_fn(32, 32, |x, y| {
            Rgba([((x * 8) % 255) as u8, ((y * 8) % 255) as u8, 128, 255])
        });
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let norm = synthesize_normal_map_png(&png, 2.0).unwrap();
        assert_eq!(&norm[0..8], b"\x89PNG\r\n\x1a\n");
        let small = optimize_texture_png(&png, 16).unwrap();
        assert!(!small.is_empty());
    }
}
