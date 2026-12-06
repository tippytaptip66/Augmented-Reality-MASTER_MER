use crate::{GrayImageF32, gaussian_blur, sobel_gradients};
use glam::Vec2;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrbKeypoint {
    pub pt: Vec2,
    pub angle: f32,
    pub response: f32,
    pub octave: u8,
    pub descriptor: [u64; 4], // 256-bit Rotated BRIEF descriptor
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiftKeypoint {
    pub pt: Vec2,
    pub scale: f32,
    pub angle: f32,
    pub response: f32,
    #[serde(with = "arr128_serde")]
    pub descriptor: [f32; 128],
}

mod arr128_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(arr: &[f32; 128], s: S) -> Result<S::Ok, S::Error> {
        arr.as_slice().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; 128], D::Error> {
        let v = Vec::<f32>::deserialize(d)?;
        v.try_into()
            .map_err(|_| serde::de::Error::custom("expected 128-element SIFT descriptor"))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct OrbMatch {
    pub idx1: usize,
    pub idx2: usize,
    pub distance: u32,
}

const FAST_OFFSETS: [(i32, i32); 16] = [
    (0, -3),
    (1, -3),
    (2, -2),
    (3, -1),
    (3, 0),
    (3, 1),
    (2, 2),
    (1, 3),
    (0, 3),
    (-1, 3),
    (-2, 2),
    (-3, 1),
    (-3, 0),
    (-3, -1),
    (-2, -2),
    (-1, -3),
];

/// FAST-9 corner detector with non-maximum suppression.
pub fn detect_fast9(img: &GrayImageF32, threshold: f32, max_points: usize) -> Vec<(f32, f32, f32)> {
    let w = img.width as i32;
    let h = img.height as i32;
    if w < 10 || h < 10 {
        return Vec::new();
    }
    let mut scores = vec![0.0_f32; (w * h) as usize];
    for y in 3..h - 3 {
        for x in 3..w - 3 {
            let c = img.get(x, y);
            let hi = c + threshold;
            let lo = c - threshold;
            // Quick 4-cardinal rejection
            let c0 = img.get(x, y - 3);
            let c4 = img.get(x + 3, y);
            let c8 = img.get(x, y + 3);
            let c12 = img.get(x - 3, y);
            let hi_card = (c0 > hi) as u8 + (c4 > hi) as u8 + (c8 > hi) as u8 + (c12 > hi) as u8;
            let lo_card = (c0 < lo) as u8 + (c4 < lo) as u8 + (c8 < lo) as u8 + (c12 < lo) as u8;
            if hi_card < 3 && lo_card < 3 {
                continue;
            }
            let mut run_hi = 0_u8;
            let mut run_lo = 0_u8;
            let mut max_hi = 0_u8;
            let mut max_lo = 0_u8;
            let mut sum_diff = 0.0_f32;
            for k in 0..24 {
                let (dx, dy) = FAST_OFFSETS[k % 16];
                let p = img.get(x + dx, y + dy);
                if p > hi {
                    run_hi += 1;
                    run_lo = 0;
                    max_hi = max_hi.max(run_hi);
                } else if p < lo {
                    run_lo += 1;
                    run_hi = 0;
                    max_lo = max_lo.max(run_lo);
                } else {
                    run_hi = 0;
                    run_lo = 0;
                }
                if k < 16 {
                    sum_diff += (p - c).abs();
                }
            }
            if max_hi >= 9 || max_lo >= 9 {
                scores[(y * w + x) as usize] = sum_diff;
            }
        }
    }

    let mut corners = Vec::new();
    for y in 4..h - 4 {
        for x in 4..w - 4 {
            let s = scores[(y * w + x) as usize];
            if s <= 0.0 {
                continue;
            }
            let mut is_max = true;
            'nms: for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx != 0 || dy != 0 {
                        if scores[((y + dy) * w + (x + dx)) as usize] > s {
                            is_max = false;
                            break 'nms;
                        }
                    }
                }
            }
            if is_max {
                corners.push((x as f32, y as f32, s));
            }
        }
    }
    corners.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    corners.truncate(max_points);
    corners
}

// Deterministic pseudo-random BRIEF pair offsets within [-12, 12] radius.
fn brief_pair(bit: usize) -> ((f32, f32), (f32, f32)) {
    let h1 = ((bit as u64)
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
        >> 32) as i64;
    let h2 = ((bit as u64 + 257)
        .wrapping_mul(2862933555777941757)
        .wrapping_add(3037000493)
        >> 32) as i64;
    let x1 = ((h1 % 23) - 11) as f32;
    let y1 = (((h1 / 23) % 23) - 11) as f32;
    let x2 = ((h2 % 23) - 11) as f32;
    let y2 = (((h2 / 23) % 23) - 11) as f32;
    ((x1, y1), (x2, y2))
}

/// Extract multi-scale ORB-style oriented FAST + Rotated 256-bit BRIEF keypoints.
pub fn extract_orb(img: &GrayImageF32, max_keypoints: usize) -> Vec<OrbKeypoint> {
    let mut cur = img.clone();
    let mut out = Vec::new();
    let per_octave = (max_keypoints / 2).max(150);

    for oct in 0..3_u8 {
        if cur.width < 24 || cur.height < 24 {
            break;
        }
        let smoothed = gaussian_blur(&cur, 1.1);
        let scale_factor = (1_u32 << oct) as f32;
        let corners = detect_fast9(&cur, 0.05, per_octave);

        for (cx, cy, resp) in corners {
            if cx < 14.0
                || cy < 14.0
                || cx > (cur.width as f32 - 15.0)
                || cy > (cur.height as f32 - 15.0)
            {
                continue;
            }
            // Intensity centroid orientation
            let mut m10 = 0.0_f32;
            let mut m01 = 0.0_f32;
            for dy in -7..=7 {
                for dx in -7..=7 {
                    if dx * dx + dy * dy <= 49 {
                        let v = smoothed.get(cx as i32 + dx, cy as i32 + dy);
                        m10 += dx as f32 * v;
                        m01 += dy as f32 * v;
                    }
                }
            }
            let angle = m01.atan2(m10);
            let (sin_a, cos_a) = angle.sin_cos();

            let mut desc = [0_u64; 4];
            for bit in 0..256 {
                let ((x1, y1), (x2, y2)) = brief_pair(bit);
                let rx1 = cos_a * x1 - sin_a * y1;
                let ry1 = sin_a * x1 + cos_a * y1;
                let rx2 = cos_a * x2 - sin_a * y2;
                let ry2 = sin_a * x2 + cos_a * y2;
                let p1 = smoothed.sample_bilinear(cx + rx1, cy + ry1);
                let p2 = smoothed.sample_bilinear(cx + rx2, cy + ry2);
                if p1 < p2 {
                    desc[bit / 64] |= 1_u64 << (bit % 64);
                }
            }

            out.push(OrbKeypoint {
                pt: Vec2::new(cx * scale_factor, cy * scale_factor),
                angle,
                response: resp,
                octave: oct,
                descriptor: desc,
            });
        }
        cur = cur.downsample_half();
    }
    out.sort_by(|a, b| {
        b.response
            .partial_cmp(&a.response)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(max_keypoints);
    out
}

#[inline]
pub fn hamming_distance_256(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    (a[0] ^ b[0]).count_ones()
        + (a[1] ^ b[1]).count_ones()
        + (a[2] ^ b[2]).count_ones()
        + (a[3] ^ b[3]).count_ones()
}

/// Match ORB descriptors with Lowe's ratio test and optional max Hamming distance.
pub fn match_orb_ratio(
    kps1: &[OrbKeypoint],
    kps2: &[OrbKeypoint],
    ratio: f32,
    max_hamming: u32,
) -> Vec<OrbMatch> {
    if kps1.is_empty() || kps2.len() < 2 {
        return Vec::new();
    }
    let find_match = |i: usize, k1: &OrbKeypoint| -> Option<OrbMatch> {
        let mut best_d = u32::MAX;
        let mut second_d = u32::MAX;
        let mut best_j = 0;
        for (j, k2) in kps2.iter().enumerate() {
            let d = hamming_distance_256(&k1.descriptor, &k2.descriptor);
            if d < best_d {
                second_d = best_d;
                best_d = d;
                best_j = j;
            } else if d < second_d {
                second_d = d;
            }
        }
        if best_d <= max_hamming && (best_d as f32) < ratio * (second_d.max(1) as f32) {
            Some(OrbMatch {
                idx1: i,
                idx2: best_j,
                distance: best_d,
            })
        } else {
            None
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        (0..kps1.len())
            .into_par_iter()
            .filter_map(|i| find_match(i, &kps1[i]))
            .collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        (0..kps1.len())
            .filter_map(|i| find_match(i, &kps1[i]))
            .collect()
    }
}

/// SIFT-style Difference-of-Gaussians (DoG) scale-space keypoint & 128-D L2-normalized descriptor extractor.
pub fn extract_sift(img: &GrayImageF32, max_keypoints: usize) -> Vec<SiftKeypoint> {
    let sigmas = [1.2_f32, 1.6, 2.1, 2.7];
    let blurs: Vec<GrayImageF32> = sigmas.iter().map(|&s| gaussian_blur(img, s)).collect();
    let mut dogs = Vec::with_capacity(3);
    for k in 0..3 {
        let diff: Vec<f32> = blurs[k + 1]
            .data
            .iter()
            .zip(blurs[k].data.iter())
            .map(|(a, b)| a - b)
            .collect();
        dogs.push(GrayImageF32 {
            width: img.width,
            height: img.height,
            data: diff,
        });
    }

    let (gx, gy) = sobel_gradients(&blurs[1]);
    let w = img.width as i32;
    let h = img.height as i32;
    let mut kps = Vec::new();

    for y in 10..h - 10 {
        for x in 10..w - 10 {
            let v = dogs[1].get(x, y);
            if v.abs() < 0.015 {
                continue;
            }
            let is_max = v > 0.0;
            let mut extremum = true;
            'nbr: for l in 0..3 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if l == 1 && dx == 0 && dy == 0 {
                            continue;
                        }
                        let nv = dogs[l].get(x + dx, y + dy);
                        if (is_max && nv >= v) || (!is_max && nv <= v) {
                            extremum = false;
                            break 'nbr;
                        }
                    }
                }
            }
            if !extremum {
                continue;
            }

            // Dominant orientation from 36-bin histogram
            let mut hist = [0.0_f32; 36];
            for dy in -4..=4 {
                for dx in -4..=4 {
                    let idx = (y + dy) as usize * img.width as usize + (x + dx) as usize;
                    let m = (gx[idx] * gx[idx] + gy[idx] * gy[idx]).sqrt();
                    let ang = gy[idx].atan2(gx[idx]).rem_euclid(std::f32::consts::TAU);
                    let bin = ((ang / std::f32::consts::TAU) * 36.0) as usize % 36;
                    hist[bin] += m;
                }
            }
            let best_bin = hist
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i)
                .unwrap_or(0);
            let angle = (best_bin as f32 + 0.5) * std::f32::consts::TAU / 36.0;
            let (sin_a, cos_a) = angle.sin_cos();

            // 4x4 spatial cells x 8 orientation bins = 128 floats
            let mut desc = [0.0_f32; 128];
            for sy in -8..8 {
                for sx in -8..8 {
                    let rx = cos_a * sx as f32 - sin_a * sy as f32;
                    let ry = sin_a * sx as f32 + cos_a * sy as f32;
                    let ix = (x as f32 + rx).round() as i32;
                    let iy = (y as f32 + ry).round() as i32;
                    if ix < 0 || iy < 0 || ix >= w || iy >= h {
                        continue;
                    }
                    let idx = iy as usize * img.width as usize + ix as usize;
                    let m = (gx[idx] * gx[idx] + gy[idx] * gy[idx]).sqrt();
                    let ang = (gy[idx].atan2(gx[idx]) - angle).rem_euclid(std::f32::consts::TAU);
                    let obin = ((ang / std::f32::consts::TAU) * 8.0) as usize % 8;
                    let cx_cell = ((sx + 8) / 4).min(3) as usize;
                    let cy_cell = ((sy + 8) / 4).min(3) as usize;
                    desc[(cy_cell * 4 + cx_cell) * 8 + obin] += m;
                }
            }

            // L2 normalize + clamp 0.2 + re-normalize
            let norm1 = desc.iter().map(|d| d * d).sum::<f32>().sqrt().max(1e-6);
            for d in &mut desc {
                *d = (*d / norm1).min(0.2);
            }
            let norm2 = desc.iter().map(|d| d * d).sum::<f32>().sqrt().max(1e-6);
            for d in &mut desc {
                *d /= norm2;
            }

            kps.push(SiftKeypoint {
                pt: Vec2::new(x as f32, y as f32),
                scale: sigmas[1],
                angle,
                response: v.abs(),
                descriptor: desc,
            });
        }
    }

    kps.sort_by(|a, b| {
        b.response
            .partial_cmp(&a.response)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    kps.truncate(max_keypoints);
    kps
}

pub fn match_sift_ratio(
    kps1: &[SiftKeypoint],
    kps2: &[SiftKeypoint],
    ratio: f32,
) -> Vec<(usize, usize, f32)> {
    if kps1.is_empty() || kps2.len() < 2 {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for (i, k1) in kps1.iter().enumerate() {
        let mut best = f32::INFINITY;
        let mut second = f32::INFINITY;
        let mut best_j = 0;
        for (j, k2) in kps2.iter().enumerate() {
            let d2: f32 = k1
                .descriptor
                .iter()
                .zip(k2.descriptor.iter())
                .map(|(a, b)| {
                    let diff = a - b;
                    diff * diff
                })
                .sum();
            if d2 < best {
                second = best;
                best = d2;
                best_j = j;
            } else if d2 < second {
                second = d2;
            }
        }
        if best.sqrt() < ratio * second.sqrt().max(1e-6) {
            matches.push((i, best_j, best.sqrt()));
        }
    }
    matches
}
