use ar_core::{ArError, ArResult};
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba, RgbaImage};
use qrcode::{EcLevel, QrCode};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum QrEcLevel {
    L,
    M,
    Q,
    H,
}

impl QrEcLevel {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "L" => Self::L,
            "M" => Self::M,
            "Q" => Self::Q,
            _ => Self::H,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::L => "L",
            Self::M => "M",
            Self::Q => "Q",
            Self::H => "H",
        }
    }

    fn to_qrcode_ec(self) -> EcLevel {
        match self {
            Self::L => EcLevel::L,
            Self::M => EcLevel::M,
            Self::Q => EcLevel::Q,
            Self::H => EcLevel::H,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QrRenderOptions {
    pub ec_level: QrEcLevel,
    pub fg_hex: String,
    pub bg_hex: String,
    pub module_px: u32,
    pub quiet_zone_modules: u32,
    pub logo_png_bytes: Option<Vec<u8>>,
}

impl Default for QrRenderOptions {
    fn default() -> Self {
        Self {
            ec_level: QrEcLevel::H,
            fg_hex: "#0F172A".to_string(),
            bg_hex: "#FFFFFF".to_string(),
            module_px: 10,
            quiet_zone_modules: 4,
            logo_png_bytes: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GeneratedQrArtifacts {
    pub target_url: String,
    pub svg: String,
    pub png_bytes: Vec<u8>,
    pub module_count: usize,
}

pub fn parse_hex_rgba(hex: &str, default: [u8; 4]) -> [u8; 4] {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return [r, g, b, 255];
    }
    default
}

/// Generate standards-compliant SVG and PNG QR codes with guaranteed quiet zones and optional center logo.
pub fn generate_qr_code(url: &str, opts: &QrRenderOptions) -> ArResult<GeneratedQrArtifacts> {
    if url.is_empty() || url.len() > 2048 {
        return Err(ArError::Validation(
            "QR target URL must be 1..=2048 bytes".to_string(),
        ));
    }
    let quiet = opts.quiet_zone_modules.max(4);
    let module_px = opts.module_px.clamp(4, 32);
    let ec = if opts.logo_png_bytes.is_some() {
        QrEcLevel::H
    } else {
        opts.ec_level
    };

    let code = QrCode::with_error_correction_level(url.as_bytes(), ec.to_qrcode_ec())
        .map_err(|e| ArError::Processing(format!("QR encoding failed: {e}")))?;
    let module_count = code.width();

    let fg_rgba = parse_hex_rgba(&opts.fg_hex, [15, 23, 42, 255]);
    let bg_rgba = parse_hex_rgba(&opts.bg_hex, [255, 255, 255, 255]);

    // SVG output
    let svg = code
        .render()
        .min_dimensions(
            module_count as u32 * module_px,
            module_count as u32 * module_px,
        )
        .quiet_zone(true)
        .dark_color(qrcode::render::svg::Color(&format!(
            "#{:02x}{:02x}{:02x}",
            fg_rgba[0], fg_rgba[1], fg_rgba[2]
        )))
        .light_color(qrcode::render::svg::Color(&format!(
            "#{:02x}{:02x}{:02x}",
            bg_rgba[0], bg_rgba[1], bg_rgba[2]
        )))
        .build();

    // High-contrast PNG output with explicit quiet zone
    let total_modules = module_count as u32 + quiet * 2;
    let img_px = total_modules * module_px;
    let mut img: RgbaImage = ImageBuffer::from_pixel(img_px, img_px, Rgba(bg_rgba));

    for my in 0..module_count {
        for mx in 0..module_count {
            if code[(mx, my)] == qrcode::Color::Dark {
                let x0 = (mx as u32 + quiet) * module_px;
                let y0 = (my as u32 + quiet) * module_px;
                for py in y0..y0 + module_px {
                    for px in x0..x0 + module_px {
                        img.put_pixel(px, py, Rgba(fg_rgba));
                    }
                }
            }
        }
    }

    if let Some(logo_bytes) = &opts.logo_png_bytes
        && let Ok(logo_dyn) = image::load_from_memory(logo_bytes)
    {
        // Keep logo within 18% width so EC-H easily recovers obscured center modules
        let max_logo_dim = ((module_count as f32 * module_px as f32) * 0.18).round() as u32;
        if max_logo_dim >= 12 {
            let resized = logo_dyn
                .resize(
                    max_logo_dim,
                    max_logo_dim,
                    image::imageops::FilterType::Lanczos3,
                )
                .to_rgba8();
            let pad = (module_px / 2).max(4);
            let box_w = resized.width() + pad * 2;
            let box_h = resized.height() + pad * 2;
            let bx0 = (img_px - box_w) / 2;
            let by0 = (img_px - box_h) / 2;
            for py in by0..by0 + box_h {
                for px in bx0..bx0 + box_w {
                    img.put_pixel(px, py, Rgba(bg_rgba));
                }
            }
            image::imageops::overlay(&mut img, &resized, (bx0 + pad) as i64, (by0 + pad) as i64);
        }
    }

    let mut png_bytes = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| ArError::Processing(format!("QR PNG encode failed: {e}")))?;

    Ok(GeneratedQrArtifacts {
        target_url: url.to_string(),
        svg,
        png_bytes,
        module_count,
    })
}

/// Independent QR decoder verification using `rqrr`.
pub fn decode_qr_png(png_bytes: &[u8]) -> ArResult<String> {
    let img = image::load_from_memory(png_bytes)
        .map_err(|e| ArError::Processing(format!("QR image decode failed: {e}")))?
        .to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(img);
    let grids = prepared.detect_grids();
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            return Ok(content);
        }
    }
    Err(ArError::Processing(
        "failed to decode QR code from PNG".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_and_decodes_qr_roundtrip() {
        let url = "https://ar.example.org/ar/AbC123XyZ";
        let qr = generate_qr_code(url, &QrRenderOptions::default()).unwrap();
        assert!(qr.svg.contains("<svg"));
        let decoded = decode_qr_png(&qr.png_bytes).unwrap();
        assert_eq!(decoded, url);
    }

    #[test]
    fn generates_and_decodes_qr_with_center_logo_and_custom_colors() {
        let mut logo = RgbaImage::new(32, 32);
        for p in logo.pixels_mut() {
            *p = Rgba([220, 38, 38, 255]);
        }
        let mut logo_png = Vec::new();
        DynamicImage::ImageRgba8(logo)
            .write_to(&mut Cursor::new(&mut logo_png), ImageFormat::Png)
            .unwrap();

        let url = "https://ar.example.org/ar/LogoTest99";
        let opts = QrRenderOptions {
            ec_level: QrEcLevel::H,
            fg_hex: "#1E293B".to_string(),
            bg_hex: "#F8FAFC".to_string(),
            module_px: 10,
            quiet_zone_modules: 4,
            logo_png_bytes: Some(logo_png),
        };
        let qr = generate_qr_code(url, &opts).unwrap();
        let decoded = decode_qr_png(&qr.png_bytes).unwrap();
        assert_eq!(decoded, url);
    }
}
