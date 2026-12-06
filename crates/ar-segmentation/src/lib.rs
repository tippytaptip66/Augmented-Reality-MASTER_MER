use ar_core::{ArError, ArResult};
use ar_inference::{
    DepthEstimationResult, DepthModel, ImageAnalysisResult, ModelRegistry, OrtOnnxSession,
    SegmentationModel, SegmentationResult,
};
use ar_vision::{GrayImageF32, gaussian_blur, sobel_gradients};
use async_trait::async_trait;
use image::{DynamicImage, GenericImageView, ImageBuffer, ImageFormat, Rgba, RgbaImage};
use ndarray::{Array2, Array4};
use std::io::Cursor;

pub fn preprocess_image_nchw(
    img: &DynamicImage,
    target_w: u32,
    target_h: u32,
    mean: [f32; 3],
    std: [f32; 3],
) -> Array4<f32> {
    let resized = img
        .resize_exact(target_w, target_h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut tensor = Array4::<f32>::zeros((1, 3, target_h as usize, target_w as usize));
    for y in 0..target_h as usize {
        for x in 0..target_w as usize {
            let p = resized.get_pixel(x as u32, y as u32);
            for c in 0..3 {
                tensor[[0, c, y, x]] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
            }
        }
    }
    tensor
}

pub struct HybridSegmentationPipeline {
    ort_session: Option<tokio::sync::Mutex<OrtOnnxSession>>,
}

impl HybridSegmentationPipeline {
    pub fn from_registry(registry: &ModelRegistry, ort_lib: Option<&str>) -> Self {
        let ort_session = registry
            .verified_weights_path("u2netp-salient-seg")
            .ok()
            .and_then(|p| OrtOnnxSession::try_load(p, ort_lib).ok())
            .map(tokio::sync::Mutex::new);
        Self { ort_session }
    }

    pub fn is_onnx_active(&self) -> bool {
        self.ort_session.is_some()
    }
}

#[async_trait]
impl SegmentationModel for HybridSegmentationPipeline {
    async fn segment(&self, rgb_nchw: &Array4<f32>) -> ArResult<SegmentationResult> {
        if let Some(mtx) = &self.ort_session {
            let mut guard = mtx.lock().await;
            let (shape, flat) = guard.run_f32_nchw(rgb_nchw)?;
            if shape.len() >= 4 {
                let h = shape[2];
                let w = shape[3];
                let mut mask = Array2::<f32>::zeros((h, w));
                let mut min_v = f32::INFINITY;
                let mut max_v = f32::NEG_INFINITY;
                for y in 0..h {
                    for x in 0..w {
                        let v = flat[y * w + x];
                        min_v = min_v.min(v);
                        max_v = max_v.max(v);
                        mask[[y, x]] = v;
                    }
                }
                let span = (max_v - min_v).max(1e-6);
                mask.mapv_inplace(|v| ((v - min_v) / span).clamp(0.0, 1.0));
                return Ok(SegmentationResult {
                    mask_alpha: mask,
                    runtime_used: "ort:u2netp".to_string(),
                });
            }
        }

        // Pure-Rust baseline saliency segmentation (border color model + gradient energy + center prior)
        let (_, _, h, w) = rgb_nchw.dim();
        let mask = salient_foreground_baseline(rgb_nchw, h, w);
        Ok(SegmentationResult {
            mask_alpha: mask,
            runtime_used: "rust_baseline:border_saliency".to_string(),
        })
    }
}

fn salient_foreground_baseline(rgb_nchw: &Array4<f32>, h: usize, w: usize) -> Array2<f32> {
    // Undo approximate normalization if centered around 0, map back to [0, 1]
    let sample_rgb = |y: usize, x: usize| -> [f32; 3] {
        [
            (rgb_nchw[[0, 0, y, x]] * 0.229 + 0.485).clamp(0.0, 1.0),
            (rgb_nchw[[0, 1, y, x]] * 0.224 + 0.456).clamp(0.0, 1.0),
            (rgb_nchw[[0, 2, y, x]] * 0.225 + 0.406).clamp(0.0, 1.0),
        ]
    };

    // Estimate background color statistics from 6px outer border ring
    let mut bg_sum = [0.0_f64; 3];
    let mut bg_cnt = 0.0_f64;
    let margin = (h.min(w) / 16).max(2);
    for y in 0..h {
        for x in 0..w {
            if y < margin || y >= h - margin || x < margin || x >= w - margin {
                let c = sample_rgb(y, x);
                bg_sum[0] += c[0] as f64;
                bg_sum[1] += c[1] as f64;
                bg_sum[2] += c[2] as f64;
                bg_cnt += 1.0;
            }
        }
    }
    let bg_mean = [
        (bg_sum[0] / bg_cnt.max(1.0)) as f32,
        (bg_sum[1] / bg_cnt.max(1.0)) as f32,
        (bg_sum[2] / bg_cnt.max(1.0)) as f32,
    ];

    let mut luma = vec![0.0_f32; w * h];
    let mut color_dist = vec![0.0_f32; w * h];
    let mut max_d = 1e-4_f32;
    for y in 0..h {
        for x in 0..w {
            let c = sample_rgb(y, x);
            luma[y * w + x] = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let d = ((c[0] - bg_mean[0]).powi(2)
                + (c[1] - bg_mean[1]).powi(2)
                + (c[2] - bg_mean[2]).powi(2))
            .sqrt();
            color_dist[y * w + x] = d;
            max_d = max_d.max(d);
        }
    }

    let gray = GrayImageF32 {
        width: w as u32,
        height: h as u32,
        data: luma,
    };
    let smoothed = gaussian_blur(&gray, 1.4);
    let (gx, gy) = sobel_gradients(&smoothed);

    let mut score = Array2::<f32>::zeros((h, w));
    for y in 0..h {
        let ny = (y as f32 / (h.max(1) - 1).max(1) as f32) * 2.0 - 1.0;
        for x in 0..w {
            let nx = (x as f32 / (w.max(1) - 1).max(1) as f32) * 2.0 - 1.0;
            let center_prior = (-0.8 * (nx * nx + ny * ny)).exp();
            let d_norm = (color_dist[y * w + x] / max_d).clamp(0.0, 1.0);
            let edge =
                ((gx[y * w + x].powi(2) + gy[y * w + x].powi(2)).sqrt() * 2.5).clamp(0.0, 1.0);
            let raw = 0.72 * d_norm + 0.18 * edge + 0.10 * center_prior;
            // Smooth sigmoid ramp around adaptive threshold
            let alpha = 1.0 / (1.0 + (-(raw - 0.28) * 14.0).exp());
            score[[y, x]] = alpha.clamp(0.0, 1.0);
        }
    }
    score
}

/// Apply soft alpha matte to an input image and center the foreground object on a neutral gray/transparent canvas.
pub fn extract_foreground_rgba(img: &DynamicImage, mask: &Array2<f32>) -> RgbaImage {
    let (mh, mw) = mask.dim();
    let rgba = img
        .resize_exact(mw as u32, mh as u32, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let mut out = RgbaImage::new(mw as u32, mh as u32);
    for y in 0..mh {
        for x in 0..mw {
            let p = rgba.get_pixel(x as u32, y as u32);
            let a = (mask[[y, x]].clamp(0.0, 1.0) * 255.0).round() as u8;
            out.put_pixel(x as u32, y as u32, Rgba([p[0], p[1], p[2], a]));
        }
    }
    out
}

pub struct HybridDepthPipeline {
    ort_session: Option<tokio::sync::Mutex<OrtOnnxSession>>,
}

impl HybridDepthPipeline {
    pub fn from_registry(registry: &ModelRegistry, ort_lib: Option<&str>) -> Self {
        let ort_session = registry
            .verified_weights_path("depth-anything-v2-small")
            .ok()
            .and_then(|p| OrtOnnxSession::try_load(p, ort_lib).ok())
            .map(tokio::sync::Mutex::new);
        Self { ort_session }
    }
}

#[async_trait]
impl DepthModel for HybridDepthPipeline {
    async fn estimate_depth(&self, rgb_nchw: &Array4<f32>) -> ArResult<DepthEstimationResult> {
        if let Some(mtx) = &self.ort_session {
            let mut guard = mtx.lock().await;
            let (shape, flat) = guard.run_f32_nchw(rgb_nchw)?;
            if shape.len() >= 3 {
                let h = shape[shape.len() - 2];
                let w = shape[shape.len() - 1];
                let mut depth = Array2::<f32>::zeros((h, w));
                let mut min_d = f32::INFINITY;
                let mut max_d = f32::NEG_INFINITY;
                for y in 0..h {
                    for x in 0..w {
                        let v = flat[y * w + x];
                        min_d = min_d.min(v);
                        max_d = max_d.max(v);
                        depth[[y, x]] = v;
                    }
                }
                let span = (max_d - min_d).max(1e-6);
                depth.mapv_inplace(|v| ((v - min_d) / span).clamp(0.0, 1.0));
                let conf = Array2::from_elem((h, w), 0.85_f32);
                return Ok(DepthEstimationResult {
                    relative_depth: depth,
                    confidence: conf,
                    runtime_used: "ort:depth-anything-v2-small".to_string(),
                    is_metric: false,
                });
            }
        }

        // Pure-Rust baseline relative depth from foreground distance transform + shading + vertical cue
        let (_, _, h, w) = rgb_nchw.dim();
        let mask = salient_foreground_baseline(rgb_nchw, h, w);
        let mut luma = vec![0.0_f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let r = (rgb_nchw[[0, 0, y, x]] * 0.229 + 0.485).clamp(0.0, 1.0);
                let g = (rgb_nchw[[0, 1, y, x]] * 0.224 + 0.456).clamp(0.0, 1.0);
                let b = (rgb_nchw[[0, 2, y, x]] * 0.225 + 0.406).clamp(0.0, 1.0);
                luma[y * w + x] = 0.299 * r + 0.587 * g + 0.114 * b;
            }
        }
        let gray = GrayImageF32 {
            width: w as u32,
            height: h as u32,
            data: luma.clone(),
        };
        let (gx, gy) = sobel_gradients(&gray);

        // Approximate chamfer distance inside foreground mask for inflated 3D relief
        let mut dist = vec![0.0_f32; w * h];
        for y in 0..h {
            for x in 0..w {
                if mask[[y, x]] > 0.45 {
                    dist[y * w + x] = 1000.0;
                }
            }
        }
        for y in 1..h {
            for x in 1..w {
                let i = y * w + x;
                dist[i] = dist[i]
                    .min(dist[(y - 1) * w + x] + 1.0)
                    .min(dist[y * w + x - 1] + 1.0);
            }
        }
        for y in (0..h - 1).rev() {
            for x in (0..w - 1).rev() {
                let i = y * w + x;
                dist[i] = dist[i]
                    .min(dist[(y + 1) * w + x] + 1.0)
                    .min(dist[y * w + x + 1] + 1.0);
            }
        }
        let max_dist = dist.iter().copied().fold(1.0_f32, f32::max);

        let mut rel_depth = Array2::<f32>::zeros((h, w));
        let mut conf = Array2::<f32>::zeros((h, w));
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let inflate = (dist[idx] / max_dist).sqrt();
                let shading = luma[idx] * 0.25;
                let edge_mag = (gx[idx] * gx[idx] + gy[idx] * gy[idx]).sqrt();
                rel_depth[[y, x]] = (0.75 * inflate + shading * mask[[y, x]]).clamp(0.0, 1.0);
                conf[[y, x]] = (0.35 + 0.45 * mask[[y, x]] - 0.2 * edge_mag).clamp(0.1, 0.9);
            }
        }

        Ok(DepthEstimationResult {
            relative_depth: rel_depth,
            confidence: conf,
            runtime_used: "rust_baseline:silhouette_shading_depth".to_string(),
            is_metric: false,
        })
    }
}

pub fn visualize_depth_png(depth: &Array2<f32>) -> ArResult<Vec<u8>> {
    let (h, w) = depth.dim();
    let mut img: RgbaImage = ImageBuffer::new(w as u32, h as u32);
    for y in 0..h {
        for x in 0..w {
            let t = depth[[y, x]].clamp(0.0, 1.0);
            // Smooth perceptual plasma-like palette
            let r = ((t * 1.6 - 0.3).clamp(0.0, 1.0) * 255.0) as u8;
            let g = (((t * std::f32::consts::PI).sin()).clamp(0.0, 1.0) * 230.0) as u8;
            let b = (((1.0 - t) * 1.4).clamp(0.0, 1.0) * 255.0) as u8;
            img.put_pixel(x as u32, y as u32, Rgba([r, g, b, 255]));
        }
    }
    let mut png = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    Ok(png)
}

pub async fn analyze_image_content(
    registry: &ModelRegistry,
    image_bytes: &[u8],
    prompt: Option<&str>,
) -> ArResult<ImageAnalysisResult> {
    let img = image::load_from_memory(image_bytes)
        .map_err(|e| ArError::UnsupportedMediaType(format!("image decode failed: {e}")))?;
    let thumb = img.resize(128, 128, image::imageops::FilterType::Triangle);
    let nchw = preprocess_image_nchw(
        &thumb,
        128,
        128,
        [0.485, 0.456, 0.406],
        [0.229, 0.224, 0.225],
    );
    let seg = HybridSegmentationPipeline::from_registry(registry, None);
    let mask = seg.segment(&nchw).await?;
    let fg_cov = mask.mask_alpha.iter().filter(|&&a| a > 0.5).count() as f32
        / mask.mask_alpha.len().max(1) as f32;

    let gray = GrayImageF32::from_dynamic(&thumb);
    let (gx, gy) = sobel_gradients(&gray);
    let edge_density = gx
        .iter()
        .zip(gy.iter())
        .filter(|(a, b)| (*a * *a + *b * *b).sqrt() > 0.12)
        .count() as f32
        / gx.len().max(1) as f32;

    let rgb = thumb.to_rgb8();
    let mut r_sum = 0_u64;
    let mut g_sum = 0_u64;
    let mut b_sum = 0_u64;
    let mut luma_sum = 0.0_f64;
    let mut cnt = 0_u64;
    let mut fg_r = 0_u64;
    let mut fg_g = 0_u64;
    let mut fg_b = 0_u64;
    let mut fg_cnt = 0_u64;

    let (w, h) = rgb.dimensions();
    for y in 0..h {
        for x in 0..w {
            let p = rgb.get_pixel(x, y);
            r_sum += p[0] as u64;
            g_sum += p[1] as u64;
            b_sum += p[2] as u64;
            luma_sum += (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 255.0;
            cnt += 1;
            if mask.mask_alpha[[y as usize, x as usize]] > 0.5 {
                fg_r += p[0] as u64;
                fg_g += p[1] as u64;
                fg_b += p[2] as u64;
                fg_cnt += 1;
            }
        }
    }

    let mean_hex = format!(
        "#{:02X}{:02X}{:02X}",
        (r_sum / cnt.max(1)) as u8,
        (g_sum / cnt.max(1)) as u8,
        (b_sum / cnt.max(1)) as u8
    );
    let fg_hex = if fg_cnt > 0 {
        format!(
            "#{:02X}{:02X}{:02X}",
            (fg_r / fg_cnt) as u8,
            (fg_g / fg_cnt) as u8,
            (fg_b / fg_cnt) as u8
        )
    } else {
        mean_hex.clone()
    };
    let mean_luma = luma_sum / cnt.max(1) as f64;
    let lighting = if mean_luma < 0.28 {
        "low_light"
    } else if mean_luma > 0.78 {
        "bright_high_key"
    } else {
        "balanced"
    };

    let (orig_w, orig_h) = img.dimensions();
    let prompt_note = prompt.unwrap_or("general_scene_inspection");
    let summary = format!(
        "Analyzed {}x{} image (prompt='{}'): {:.1}% foreground subject coverage, {:.1}% structural edge density, {} lighting, dominant subject color {}.",
        orig_w,
        orig_h,
        prompt_note,
        fg_cov * 100.0,
        edge_density * 100.0,
        lighting,
        fg_hex
    );

    Ok(ImageAnalysisResult {
        summary,
        dominant_colors_hex: vec![fg_hex, mean_hex],
        edge_density,
        foreground_coverage: fg_cov,
        estimated_lighting: lighting.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn baseline_segmentation_depth_and_analysis_work() {
        let mut img = RgbaImage::from_pixel(64, 64, Rgba([240, 240, 240, 255]));
        for y in 16..48 {
            for x in 16..48 {
                img.put_pixel(x, y, Rgba([30, 80, 200, 255]));
            }
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let dyn_img = image::load_from_memory(&png).unwrap();
        let nchw = preprocess_image_nchw(
            &dyn_img,
            64,
            64,
            [0.485, 0.456, 0.406],
            [0.229, 0.224, 0.225],
        );
        let reg = ModelRegistry::load_from_dir("./models", false).unwrap();

        let seg = HybridSegmentationPipeline::from_registry(&reg, None);
        let seg_res = seg.segment(&nchw).await.unwrap();
        assert!(seg_res.mask_alpha[[32, 32]] > seg_res.mask_alpha[[2, 2]]);

        let depth = HybridDepthPipeline::from_registry(&reg, None);
        let d_res = depth.estimate_depth(&nchw).await.unwrap();
        assert!(!d_res.is_metric);
        assert!(d_res.relative_depth[[32, 32]] > d_res.relative_depth[[2, 2]]);

        let vis = visualize_depth_png(&d_res.relative_depth).unwrap();
        assert_eq!(&vis[0..8], b"\x89PNG\r\n\x1a\n");

        let analysis = analyze_image_content(&reg, &png, Some("inspect product"))
            .await
            .unwrap();
        assert!(analysis.foreground_coverage > 0.1);
    }
}
