pub mod features;
pub mod tracking;

use ar_core::{ArError, ArResult};
use image::{DynamicImage, GrayImage};

pub use features::{
    OrbKeypoint, OrbMatch, SiftKeypoint, detect_fast9, extract_orb, extract_sift,
    hamming_distance_256, match_orb_ratio, match_sift_ratio,
};
pub use tracking::{
    OpticalFlowPoint, PnpResult, RansacModelResult, lucas_kanade_flow, ransac_fundamental,
    ransac_homography, solve_pnp_ransac,
};

#[derive(Debug, Clone)]
pub struct GrayImageF32 {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>, // [0.0 .. 1.0]
}

impl GrayImageF32 {
    pub fn from_gray_u8(img: &GrayImage) -> Self {
        let (w, h) = img.dimensions();
        let data = img.as_raw().iter().map(|&b| b as f32 / 255.0).collect();
        Self {
            width: w,
            height: h,
            data,
        }
    }

    pub fn from_dynamic(img: &DynamicImage) -> Self {
        Self::from_gray_u8(&img.to_luma8())
    }

    pub fn decode_bytes(bytes: &[u8]) -> ArResult<(DynamicImage, Self)> {
        let dyn_img = image::load_from_memory(bytes)
            .map_err(|e| ArError::UnsupportedMediaType(format!("image decode failed: {e}")))?;
        let gray = Self::from_dynamic(&dyn_img);
        Ok((dyn_img, gray))
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> f32 {
        let cx = x.clamp(0, self.width as i32 - 1) as usize;
        let cy = y.clamp(0, self.height as i32 - 1) as usize;
        self.data[cy * self.width as usize + cx]
    }

    #[inline]
    pub fn sample_bilinear(&self, x: f32, y: f32) -> f32 {
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let v00 = self.get(x0, y0);
        let v10 = self.get(x0 + 1, y0);
        let v01 = self.get(x0, y0 + 1);
        let v11 = self.get(x0 + 1, y0 + 1);
        (1.0 - fy) * ((1.0 - fx) * v00 + fx * v10) + fy * ((1.0 - fx) * v01 + fx * v11)
    }

    pub fn downsample_half(&self) -> Self {
        let nw = (self.width / 2).max(1);
        let nh = (self.height / 2).max(1);
        let mut out = vec![0.0; (nw * nh) as usize];
        let blurred = gaussian_blur(self, 1.0);
        for y in 0..nh {
            for x in 0..nw {
                out[(y * nw + x) as usize] = blurred.get((x * 2) as i32, (y * 2) as i32);
            }
        }
        Self {
            width: nw,
            height: nh,
            data: out,
        }
    }
}

/// Separable 1D Gaussian convolution.
pub fn gaussian_blur(img: &GrayImageF32, sigma: f32) -> GrayImageF32 {
    if sigma <= 0.1 || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let radius = (sigma * 3.0).ceil() as i32;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0_f32;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    for i in -radius..=radius {
        let w = (-((i * i) as f32) * inv_2s2).exp();
        kernel.push(w);
        sum += w;
    }
    for w in &mut kernel {
        *w /= sum;
    }

    let w = img.width as usize;
    let h = img.height as usize;
    let mut tmp = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (k_idx, &kw) in kernel.iter().enumerate() {
                let dx = k_idx as i32 - radius;
                acc += kw * img.get(x as i32 + dx, y as i32);
            }
            tmp[y * w + x] = acc;
        }
    }

    let mut out = vec![0.0_f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (k_idx, &kw) in kernel.iter().enumerate() {
                let dy = k_idx as i32 - radius;
                let cy = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                acc += kw * tmp[cy * w + x];
            }
            out[y * w + x] = acc;
        }
    }

    GrayImageF32 {
        width: img.width,
        height: img.height,
        data: out,
    }
}

pub fn sobel_gradients(img: &GrayImageF32) -> (Vec<f32>, Vec<f32>) {
    let w = img.width as usize;
    let h = img.height as usize;
    let mut gx = vec![0.0_f32; w * h];
    let mut gy = vec![0.0_f32; w * h];
    for y in 0..h {
        let yi = y as i32;
        for x in 0..w {
            let xi = x as i32;
            let dx = -img.get(xi - 1, yi - 1) + img.get(xi + 1, yi - 1) - 2.0 * img.get(xi - 1, yi)
                + 2.0 * img.get(xi + 1, yi)
                - img.get(xi - 1, yi + 1)
                + img.get(xi + 1, yi + 1);
            let dy = -img.get(xi - 1, yi - 1) - 2.0 * img.get(xi, yi - 1) - img.get(xi + 1, yi - 1)
                + img.get(xi - 1, yi + 1)
                + 2.0 * img.get(xi, yi + 1)
                + img.get(xi + 1, yi + 1);
            gx[y * w + x] = dx * 0.25;
            gy[y * w + x] = dy * 0.25;
        }
    }
    (gx, gy)
}

/// Canny edge detector returning binary edge mask (0 or 255).
pub fn canny_edges(img: &GrayImageF32, low_thresh: f32, high_thresh: f32) -> Vec<u8> {
    let smoothed = gaussian_blur(img, 1.2);
    let (gx, gy) = sobel_gradients(&smoothed);
    let w = img.width as usize;
    let h = img.height as usize;
    let mut mag = vec![0.0_f32; w * h];
    for i in 0..w * h {
        mag[i] = (gx[i] * gx[i] + gy[i] * gy[i]).sqrt();
    }

    // Non-maximum suppression
    let mut nms = vec![0.0_f32; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let idx = y * w + x;
            let m = mag[idx];
            if m < low_thresh {
                continue;
            }
            let angle = gy[idx].atan2(gx[idx]).to_degrees().rem_euclid(180.0);
            let (m1, m2) = if !(22.5..157.5).contains(&angle) {
                (mag[idx - 1], mag[idx + 1])
            } else if angle < 67.5 {
                (mag[(y - 1) * w + x + 1], mag[(y + 1) * w + x - 1])
            } else if angle < 112.5 {
                (mag[(y - 1) * w + x], mag[(y + 1) * w + x])
            } else {
                (mag[(y - 1) * w + x - 1], mag[(y + 1) * w + x + 1])
            };
            if m >= m1 && m >= m2 {
                nms[idx] = m;
            }
        }
    }

    // Hysteresis edge tracking
    let mut edges = vec![0_u8; w * h];
    let mut stack = Vec::new();
    for i in 0..w * h {
        if nms[i] >= high_thresh {
            edges[i] = 255;
            stack.push(i);
        }
    }
    while let Some(idx) = stack.pop() {
        let cx = (idx % w) as i32;
        let cy = (idx / w) as i32;
        for dy in -1..=1 {
            for dx in -1..=1 {
                let nx = cx + dx;
                let ny = cy + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    let ni = ny as usize * w + nx as usize;
                    if edges[ni] == 0 && nms[ni] >= low_thresh {
                        edges[ni] = 255;
                        stack.push(ni);
                    }
                }
            }
        }
    }
    edges
}

/// Laplacian variance blur score (higher = sharper; < 0.0008 typically indicates severe motion/defocus blur).
pub fn laplacian_blur_score(img: &GrayImageF32) -> f64 {
    let w = img.width as usize;
    let h = img.height as usize;
    if w < 3 || h < 3 {
        return 0.0;
    }
    let mut vals = Vec::with_capacity((w - 2) * (h - 2));
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let xi = x as i32;
            let yi = y as i32;
            let lap = img.get(xi - 1, yi)
                + img.get(xi + 1, yi)
                + img.get(xi, yi - 1)
                + img.get(xi, yi + 1)
                - 4.0 * img.get(xi, yi);
            vals.push(lap as f64);
        }
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n
}

pub fn mean_abs_frame_diff(a: &GrayImageF32, b: &GrayImageF32) -> f32 {
    let n = a.data.len().min(b.data.len());
    if n == 0 {
        return 0.0;
    }
    a.data[..n]
        .iter()
        .zip(b.data[..n].iter())
        .map(|(x, y)| (x - y).abs())
        .sum::<f32>()
        / n as f32
}

#[cfg(not(target_arch = "wasm32"))]
pub fn to_kornia_gray_u8(img: &GrayImage) -> ArResult<kornia_image::Image<u8, 1>> {
    kornia_image::Image::new(
        [img.width() as usize, img.height() as usize].into(),
        img.as_raw().clone(),
    )
    .map_err(|e| ArError::Processing(format!("kornia image conversion failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_canny_and_sharpness_metrics() {
        let mut raw = vec![0.0_f32; 64 * 64];
        for y in 16..48 {
            for x in 16..48 {
                raw[y * 64 + x] = 1.0;
            }
        }
        let sharp = GrayImageF32 {
            width: 64,
            height: 64,
            data: raw,
        };
        let edges = canny_edges(&sharp, 0.08, 0.2);
        assert!(edges.iter().filter(|&&e| e == 255).count() > 60);

        let blurred = gaussian_blur(&sharp, 3.0);
        assert!(laplacian_blur_score(&sharp) > laplacian_blur_score(&blurred));
    }
}
