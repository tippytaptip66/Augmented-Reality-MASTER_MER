use crate::{MaterialSpec, MeshData, MeshVertex};
use ar_core::{ArError, ArResult};
use glam::{Vec2, Vec3};
use image::{GenericImageView, ImageFormat};
use lyon::math::point;
use lyon::path::Path;
use lyon::path::iterator::PathIterator;
use std::io::Cursor;

/// Extrude a set of 2D closed polygon rings (`outer`, `holes`) along the Z-axis with optional bevel.
pub fn extrude_polygons(
    name: &str,
    polygons: &[Vec<Vec2>], // each polygon: [outer_ring, hole1, ...] or flattened multi-ring
    depth: f32,
    bevel: f32,
    color: [f32; 4],
) -> ArResult<MeshData> {
    if polygons.is_empty() {
        return Err(ArError::Validation(
            "no 2D contours available to extrude".to_string(),
        ));
    }
    let half_z = depth.max(0.01) * 0.5;
    let bevel = bevel.clamp(0.0, half_z * 0.4);
    let mut mesh = MeshData::new(name);
    mesh.material = MaterialSpec {
        name: name.to_string(),
        base_color: color,
        metallic: 0.15,
        roughness: 0.45,
        double_sided: true,
        albedo_png: None,
    };

    for ring in polygons {
        if ring.len() < 3 {
            continue;
        }
        // Clean duplicate consecutive points
        let mut pts: Vec<Vec2> = Vec::with_capacity(ring.len());
        for &p in ring {
            if pts
                .last()
                .is_none_or(|prev| (*prev - p).length_squared() > 1e-8)
            {
                pts.push(p);
            }
        }
        if pts.len() >= 2 && (pts[0] - *pts.last().unwrap()).length_squared() < 1e-8 {
            pts.pop();
        }
        if pts.len() < 3 {
            continue;
        }

        // Compute signed area to determine winding (ensure CCW outer ring for front cap)
        let area: f32 = pts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let n = pts[(i + 1) % pts.len()];
                p.x * n.y - n.x * p.y
            })
            .sum::<f32>()
            * 0.5;
        if area.abs() < 1e-7 {
            continue;
        }
        if area < 0.0 {
            pts.reverse();
        }

        let flat: Vec<f64> = pts.iter().flat_map(|p| [p.x as f64, p.y as f64]).collect();
        let Ok(tris) = earcutr::earcut(&flat, &[], 2) else {
            continue;
        };
        if tris.len() < 3 {
            continue;
        }

        // Front cap (+Z)
        let front_base = mesh.vertices.len() as u32;
        for &p in &pts {
            mesh.vertices.push(MeshVertex {
                position: [p.x, p.y, half_z],
                normal: [0.0, 0.0, 1.0],
                uv: [p.x, p.y],
                color,
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
        for tri in tris.chunks_exact(3) {
            mesh.indices.push(front_base + tri[0] as u32);
            mesh.indices.push(front_base + tri[1] as u32);
            mesh.indices.push(front_base + tri[2] as u32);
        }

        // Back cap (-Z, reversed winding)
        let back_base = mesh.vertices.len() as u32;
        for &p in &pts {
            mesh.vertices.push(MeshVertex {
                position: [p.x, p.y, -half_z],
                normal: [0.0, 0.0, -1.0],
                uv: [p.x, p.y],
                color,
                tangent: [-1.0, 0.0, 0.0, 1.0],
            });
        }
        for tri in tris.chunks_exact(3) {
            mesh.indices.push(back_base + tri[0] as u32);
            mesh.indices.push(back_base + tri[2] as u32);
            mesh.indices.push(back_base + tri[1] as u32);
        }

        // Side walls (with optional bevel midpoint ring)
        let n = pts.len();
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            let edge = b - a;
            let len = edge.length();
            if len < 1e-6 {
                continue;
            }
            let side_n = Vec3::new(edge.y / len, -edge.x / len, 0.0);
            if bevel > 1e-4 {
                let a_in = a - Vec2::new(side_n.x, side_n.y) * (bevel * 0.35);
                let b_in = b - Vec2::new(side_n.x, side_n.y) * (bevel * 0.35);
                let z_top = half_z;
                let z_mid1 = half_z - bevel;
                let z_mid2 = -half_z + bevel;
                let z_bot = -half_z;
                add_quad(
                    &mut mesh,
                    Vec3::new(a_in.x, a_in.y, z_top),
                    Vec3::new(b_in.x, b_in.y, z_top),
                    Vec3::new(b.x, b.y, z_mid1),
                    Vec3::new(a.x, a.y, z_mid1),
                    color,
                );
                add_quad(
                    &mut mesh,
                    Vec3::new(a.x, a.y, z_mid1),
                    Vec3::new(b.x, b.y, z_mid1),
                    Vec3::new(b.x, b.y, z_mid2),
                    Vec3::new(a.x, a.y, z_mid2),
                    color,
                );
                add_quad(
                    &mut mesh,
                    Vec3::new(a.x, a.y, z_mid2),
                    Vec3::new(b.x, b.y, z_mid2),
                    Vec3::new(b_in.x, b_in.y, z_bot),
                    Vec3::new(a_in.x, a_in.y, z_bot),
                    color,
                );
            } else {
                add_quad(
                    &mut mesh,
                    Vec3::new(a.x, a.y, half_z),
                    Vec3::new(b.x, b.y, half_z),
                    Vec3::new(b.x, b.y, -half_z),
                    Vec3::new(a.x, a.y, -half_z),
                    color,
                );
            }
        }
    }

    if mesh.vertices.is_empty() {
        return Err(ArError::Validation(
            "extruded mesh produced zero triangles".to_string(),
        ));
    }
    mesh.normalize_to_unit_y_up(1.0);
    mesh.compute_normals();
    mesh.compute_tangents();
    Ok(mesh)
}

fn add_quad(mesh: &mut MeshData, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, color: [f32; 4]) {
    let base = mesh.vertices.len() as u32;
    let n = (p1 - p0).cross(p2 - p0).normalize_or(Vec3::Z).to_array();
    for (p, uv) in [
        (p0, [0.0, 0.0]),
        (p1, [1.0, 0.0]),
        (p2, [1.0, 1.0]),
        (p3, [0.0, 1.0]),
    ] {
        mesh.vertices.push(MeshVertex {
            position: p.to_array(),
            normal: n,
            uv,
            color,
            tangent: [1.0, 0.0, 0.0, 1.0],
        });
    }
    mesh.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

struct LyonOutlineBuilder {
    builder: lyon::path::path::Builder,
    offset_x: f32,
    scale: f32,
}

impl ttf_parser::OutlineBuilder for LyonOutlineBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder
            .begin(point(self.offset_x + x * self.scale, y * self.scale));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder
            .line_to(point(self.offset_x + x * self.scale, y * self.scale));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.builder.quadratic_bezier_to(
            point(self.offset_x + x1 * self.scale, y1 * self.scale),
            point(self.offset_x + x * self.scale, y * self.scale),
        );
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder.cubic_bezier_to(
            point(self.offset_x + x1 * self.scale, y1 * self.scale),
            point(self.offset_x + x2 * self.scale, y2 * self.scale),
            point(self.offset_x + x * self.scale, y * self.scale),
        );
    }

    fn close(&mut self) {
        self.builder.close();
    }
}

fn flatten_lyon_path(path: &Path, tolerance: f32) -> Vec<Vec<Vec2>> {
    let mut rings = Vec::new();
    let mut current = Vec::new();
    for evt in path.iter().flattened(tolerance) {
        match evt {
            lyon::path::Event::Begin { at } => {
                if current.len() >= 3 {
                    rings.push(current);
                }
                current = vec![Vec2::new(at.x, at.y)];
            }
            lyon::path::Event::Line { to, .. } => {
                current.push(Vec2::new(to.x, to.y));
            }
            lyon::path::Event::End { .. } => {
                if current.len() >= 3 {
                    rings.push(current);
                }
                current = Vec::new();
            }
            _ => {}
        }
    }
    if current.len() >= 3 {
        rings.push(current);
    }
    rings
}

/// AR Text: Generate 3D extruded typography using TTF/OTF outlines (or clean vector block glyphs if no font supplied).
pub fn generate_text_mesh(
    text: &str,
    font_bytes: Option<&[u8]>,
    depth: f32,
    bevel: f32,
    color: [f32; 4],
) -> ArResult<MeshData> {
    let clean_text = text.trim();
    if clean_text.is_empty() {
        return Err(ArError::Validation("AR text cannot be empty".to_string()));
    }

    let mut all_rings: Vec<Vec<Vec2>> = Vec::new();
    if let Some(bytes) = font_bytes
        && let Ok(face) = ttf_parser::Face::parse(bytes, 0)
    {
        let units_per_em = face.units_per_em().max(1) as f32;
        let scale = 1.0 / units_per_em;
        let mut cursor_x = 0.0_f32;
        for ch in clean_text.chars() {
            if let Some(gid) = face.glyph_index(ch) {
                let mut lb = LyonOutlineBuilder {
                    builder: Path::builder(),
                    offset_x: cursor_x,
                    scale,
                };
                if face.outline_glyph(gid, &mut lb).is_some() {
                    let path = lb.builder.build();
                    all_rings.extend(flatten_lyon_path(&path, 0.005));
                }
                let adv = face.glyph_hor_advance(gid).unwrap_or(500) as f32 * scale;
                cursor_x += adv;
            } else {
                cursor_x += 0.5;
            }
        }
    }

    if all_rings.is_empty() {
        // Pure-Rust geometric vector block glyphs fallback (5x7 stroke rectangles per char)
        let mut cursor_x = 0.0_f32;
        for ch in clean_text.chars() {
            if ch.is_whitespace() {
                cursor_x += 0.45;
                continue;
            }
            let bitmap = fallback_glyph_5x7(ch);
            for (row, &bits) in bitmap.iter().enumerate() {
                for col in 0..5 {
                    if (bits >> (4 - col)) & 1 == 1 {
                        let x0 = cursor_x + col as f32 * 0.11;
                        let y0 = (6 - row) as f32 * 0.12;
                        all_rings.push(vec![
                            Vec2::new(x0, y0),
                            Vec2::new(x0 + 0.10, y0),
                            Vec2::new(x0 + 0.10, y0 + 0.11),
                            Vec2::new(x0, y0 + 0.11),
                        ]);
                    }
                }
            }
            cursor_x += 0.68;
        }
    }

    extrude_polygons(
        &format!(
            "ar_text_{}",
            clean_text.chars().take(12).collect::<String>()
        ),
        &all_rings,
        depth,
        bevel,
        color,
    )
}

/// AR Logo: Parse SVG via `usvg`, flatten Bezier curves via `lyon`, triangulate via `earcutr`, and extrude 3D logo.
pub fn generate_logo_mesh_from_svg(
    svg_bytes: &[u8],
    depth: f32,
    bevel: f32,
    override_color: Option<[f32; 4]>,
) -> ArResult<MeshData> {
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_data(svg_bytes, &opt)
        .map_err(|e| ArError::UnsupportedMediaType(format!("SVG parse failed: {e}")))?;
    let mut rings = Vec::new();
    let mut detected_color = override_color.unwrap_or([0.22, 0.52, 0.96, 1.0]);

    fn collect_group(
        group: &usvg::Group,
        rings: &mut Vec<Vec<Vec2>>,
        detected_color: &mut [f32; 4],
        override_color: Option<[f32; 4]>,
    ) {
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => collect_group(g, rings, detected_color, override_color),
                usvg::Node::Path(p) => {
                    if override_color.is_none()
                        && let Some(fill) = p.fill()
                        && let usvg::Paint::Color(c) = fill.paint()
                    {
                        *detected_color = [
                            c.red as f32 / 255.0,
                            c.green as f32 / 255.0,
                            c.blue as f32 / 255.0,
                            fill.opacity().get(),
                        ];
                    }
                    let mut lb = Path::builder();
                    let mut open = false;
                    for seg in p.data().segments() {
                        match seg {
                            usvg::tiny_skia_path::PathSegment::MoveTo(pt) => {
                                if open {
                                    lb.end(false);
                                }
                                lb.begin(point(pt.x, -pt.y));
                                open = true;
                            }
                            usvg::tiny_skia_path::PathSegment::LineTo(pt) => {
                                lb.line_to(point(pt.x, -pt.y));
                            }
                            usvg::tiny_skia_path::PathSegment::QuadTo(p1, pt) => {
                                lb.quadratic_bezier_to(point(p1.x, -p1.y), point(pt.x, -pt.y));
                            }
                            usvg::tiny_skia_path::PathSegment::CubicTo(p1, p2, pt) => {
                                lb.cubic_bezier_to(
                                    point(p1.x, -p1.y),
                                    point(p2.x, -p2.y),
                                    point(pt.x, -pt.y),
                                );
                            }
                            usvg::tiny_skia_path::PathSegment::Close => {
                                if open {
                                    lb.close();
                                    open = false;
                                }
                            }
                        }
                    }
                    if open {
                        lb.end(false);
                    }
                    let path = lb.build();
                    rings.extend(flatten_lyon_path(&path, 0.25));
                }
                _ => {}
            }
        }
    }

    collect_group(tree.root(), &mut rings, &mut detected_color, override_color);
    extrude_polygons("ar_logo_svg", &rings, depth, bevel, detected_color)
}

/// AR Logo (Raster): Vectorize opaque/foreground PNG/JPG logo mask via marching squares / cell blocks + extrusion.
pub fn generate_logo_mesh_from_raster(image_bytes: &[u8], depth: f32) -> ArResult<MeshData> {
    let img = image::load_from_memory(image_bytes)
        .map_err(|e| ArError::UnsupportedMediaType(format!("logo image decode failed: {e}")))?;
    let thumb = img
        .resize(48, 48, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let (w, h) = thumb.dimensions();
    let half_z = depth.max(0.02) * 0.5;
    let mut mesh = MeshData::new("ar_logo_raster");
    let cell = 1.0 / w.max(h) as f32;

    for y in 0..h {
        for x in 0..w {
            let px = thumb.get_pixel(x, y);
            let lum = (px[0] as f32 * 0.299 + px[1] as f32 * 0.587 + px[2] as f32 * 0.114) / 255.0;
            let is_fg = px[3] > 64 && (px[3] < 250 || lum < 0.92);
            if !is_fg {
                continue;
            }
            let x0 = (x as f32 - w as f32 * 0.5) * cell;
            let y0 = ((h - 1 - y) as f32 - h as f32 * 0.5) * cell;
            let c = [
                px[0] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[2] as f32 / 255.0,
                1.0,
            ];
            add_box(
                &mut mesh,
                Vec3::new(x0, y0, -half_z),
                Vec3::new(x0 + cell, y0 + cell, half_z),
                c,
            );
        }
    }
    if mesh.vertices.is_empty() {
        return Err(ArError::Validation(
            "no foreground logo pixels detected".to_string(),
        ));
    }
    mesh.deduplicate_vertices(1e-5);
    mesh.normalize_to_unit_y_up(1.0);
    mesh.compute_normals();
    Ok(mesh)
}

/// AR Photo: Generate textured gallery photo plane with beveled frame and optional height-relief displacement.
pub fn generate_photo_frame_mesh(
    image_bytes: &[u8],
    frame_color: [f32; 4],
    relief_depth: f32,
) -> ArResult<MeshData> {
    let img = image::load_from_memory(image_bytes)
        .map_err(|e| ArError::UnsupportedMediaType(format!("photo decode failed: {e}")))?;
    let (w, h) = img.dimensions();
    let aspect = w as f32 / h.max(1) as f32;
    let half_w = 0.5 * aspect.min(1.5);
    let half_h = half_w / aspect.max(0.1);

    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;

    let mut mesh = MeshData::new("ar_photo");
    mesh.material = MaterialSpec {
        name: "photo_mat".to_string(),
        base_color: [1.0, 1.0, 1.0, 1.0],
        metallic: 0.0,
        roughness: 0.7,
        double_sided: true,
        albedo_png: Some(png_bytes),
    };

    let cols = if relief_depth > 0.001 { 32 } else { 1 };
    let rows = if relief_depth > 0.001 { 32 } else { 1 };
    let luma = img.to_luma8();

    for r in 0..=rows {
        for c in 0..=cols {
            let u = c as f32 / cols as f32;
            let v = r as f32 / rows as f32;
            let px_x = ((u * (w.saturating_sub(1)) as f32) as u32).min(w.saturating_sub(1));
            let px_y = ((v * (h.saturating_sub(1)) as f32) as u32).min(h.saturating_sub(1));
            let disp = if relief_depth > 0.001 {
                (luma.get_pixel(px_x, px_y)[0] as f32 / 255.0) * relief_depth
            } else {
                0.0
            };
            mesh.vertices.push(MeshVertex {
                position: [
                    -half_w + u * 2.0 * half_w,
                    half_h - v * 2.0 * half_h + half_h + 0.05,
                    disp,
                ],
                normal: [0.0, 0.0, 1.0],
                uv: [u, v],
                color: [1.0, 1.0, 1.0, 1.0],
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
    }
    let stride = cols + 1;
    for r in 0..rows {
        for c in 0..cols {
            let i0 = (r * stride + c) as u32;
            let i1 = i0 + 1;
            let i2 = i0 + stride as u32;
            let i3 = i2 + 1;
            mesh.indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }

    // Outer frame border
    let border = 0.04;
    let d = 0.03;
    let y_off = half_h + 0.05;
    add_box(
        &mut mesh,
        Vec3::new(-half_w - border, y_off + half_h, -d),
        Vec3::new(half_w + border, y_off + half_h + border, d * 0.5),
        frame_color,
    );
    add_box(
        &mut mesh,
        Vec3::new(-half_w - border, y_off - half_h - border, -d),
        Vec3::new(half_w + border, y_off - half_h, d * 0.5),
        frame_color,
    );
    add_box(
        &mut mesh,
        Vec3::new(-half_w - border, y_off - half_h, -d),
        Vec3::new(-half_w, y_off + half_h, d * 0.5),
        frame_color,
    );
    add_box(
        &mut mesh,
        Vec3::new(half_w, y_off - half_h, -d),
        Vec3::new(half_w + border, y_off + half_h, d * 0.5),
        frame_color,
    );

    mesh.compute_normals();
    mesh.compute_tangents();
    Ok(mesh)
}

/// AR Portal: Build inward-facing equirectangular 360-degree environment sphere + physical doorway surround.
pub fn generate_portal_mesh(
    equirect_bytes: &[u8],
    sphere_radius: f32,
    door_width: f32,
    door_height: f32,
) -> ArResult<MeshData> {
    let img = image::load_from_memory(equirect_bytes).map_err(|e| {
        ArError::UnsupportedMediaType(format!("360 portal image decode failed: {e}"))
    })?;
    let mut png_bytes = Vec::new();
    img.resize(2048, 1024, image::imageops::FilterType::Triangle)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;

    let mut mesh = MeshData::new("ar_portal_360");
    mesh.material = MaterialSpec {
        name: "portal_360_mat".to_string(),
        base_color: [1.0, 1.0, 1.0, 1.0],
        metallic: 0.0,
        roughness: 1.0,
        double_sided: true,
        albedo_png: Some(png_bytes),
    };

    let stacks = 24_u32;
    let slices = 48_u32;
    let r = sphere_radius.max(1.5);
    let cy = door_height * 0.5;
    for i in 0..=stacks {
        let v = i as f32 / stacks as f32;
        let phi = v * std::f32::consts::PI;
        for j in 0..=slices {
            let u = j as f32 / slices as f32;
            let theta = u * std::f32::consts::TAU;
            let x = r * phi.sin() * theta.cos();
            let y = r * phi.cos() + cy;
            let z = r * phi.sin() * theta.sin();
            let n = -Vec3::new(x, y - cy, z).normalize();
            mesh.vertices.push(MeshVertex {
                position: [x, y, z],
                normal: n.to_array(),
                uv: [1.0 - u, v],
                color: [1.0, 1.0, 1.0, 1.0],
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
    }

    let stride = slices + 1;
    for i in 0..stacks {
        for j in 0..slices {
            let a = i * stride + j;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            // Inward winding
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }

    // Add physical portal doorway frame anchored at Z = r
    let hw = door_width * 0.5;
    let frame_c = [0.15, 0.18, 0.25, 1.0];
    let t = 0.08;
    add_box(
        &mut mesh,
        Vec3::new(-hw - t, 0.0, r - t),
        Vec3::new(-hw, door_height, r + t),
        frame_c,
    );
    add_box(
        &mut mesh,
        Vec3::new(hw, 0.0, r - t),
        Vec3::new(hw + t, door_height, r + t),
        frame_c,
    );
    add_box(
        &mut mesh,
        Vec3::new(-hw - t, door_height, r - t),
        Vec3::new(hw + t, door_height + t, r + t),
        frame_c,
    );

    Ok(mesh)
}

fn add_box(mesh: &mut MeshData, min: Vec3, max: Vec3, color: [f32; 4]) {
    let p000 = Vec3::new(min.x, min.y, min.z);
    let p100 = Vec3::new(max.x, min.y, min.z);
    let p110 = Vec3::new(max.x, max.y, min.z);
    let p010 = Vec3::new(min.x, max.y, min.z);
    let p001 = Vec3::new(min.x, min.y, max.z);
    let p101 = Vec3::new(max.x, min.y, max.z);
    let p111 = Vec3::new(max.x, max.y, max.z);
    let p011 = Vec3::new(min.x, max.y, max.z);

    add_quad(mesh, p001, p101, p111, p011, color); // +Z
    add_quad(mesh, p100, p000, p010, p110, color); // -Z
    add_quad(mesh, p101, p100, p110, p111, color); // +X
    add_quad(mesh, p000, p001, p011, p010, color); // -X
    add_quad(mesh, p011, p111, p110, p010, color); // +Y
    add_quad(mesh, p000, p100, p101, p001, color); // -Y
}

fn fallback_glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' | '0' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b00001, 0b00001, 0b00001,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        _ => [
            0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_text_and_svg_logo_meshes() {
        let txt = generate_text_mesh("AR 3D", None, 0.2, 0.02, [1.0, 0.4, 0.1, 1.0]).unwrap();
        assert!(txt.indices.len() >= 36);

        let svg = br##"<svg viewBox="0 0 100 100" xmlns="http://www.w3.org/2000/svg"><path fill="#2563eb" d="M10 10 L90 10 L90 90 L10 90 Z"/></svg>"##;
        let logo = generate_logo_mesh_from_svg(svg, 0.15, 0.01, None).unwrap();
        assert!(logo.indices.len() >= 12);
    }
}
