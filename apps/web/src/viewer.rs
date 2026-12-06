use ar_mesh::MeshData;
use ar_renderer::OrbitCamera;
use glam::{Vec3, Vec4};
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

#[derive(Clone)]
pub struct PreviewScene {
    pub mesh: Option<MeshData>,
    pub camera: OrbitCamera,
    pub wireframe: bool,
    pub show_grid: bool,
    pub auto_rotate: bool,
    pub transparent_bg: bool,
    pub status_label: String,
}

impl Default for PreviewScene {
    fn default() -> Self {
        Self {
            mesh: ar_mesh::generate_text_mesh("AR", None, 0.2, 0.015, [0.24, 0.56, 0.98, 1.0]).ok(),
            camera: OrbitCamera::default(),
            wireframe: false,
            show_grid: true,
            auto_rotate: false,
            transparent_bg: false,
            status_label: "Default Procedural Anchor Mesh".to_string(),
        }
    }
}

/// Interactive WASM 3D preview renderer using `ar_renderer::OrbitCamera`, backface culling,
/// painter depth sorting, and Blinn-Phong + hemisphere shading over `<canvas>` (with optional
/// transparent background for live camera passthrough AR).
pub fn draw_preview_canvas(canvas: &HtmlCanvasElement, scene: &PreviewScene) {
    let Some(ctx_val) = canvas.get_context("2d").ok().flatten() else {
        return;
    };
    let Ok(ctx) = ctx_val.dyn_into::<CanvasRenderingContext2d>() else {
        return;
    };

    let w = canvas.width().max(320) as f64;
    let h = canvas.height().max(240) as f64;
    let aspect = (w / h) as f32;

    if scene.transparent_bg {
        ctx.clear_rect(0.0, 0.0, w, h);
    } else {
        ctx.set_fill_style_str("#04070f");
        ctx.fill_rect(0.0, 0.0, w, h);
    }

    let view = scene.camera.view_matrix();
    let proj = scene.camera.proj_matrix(aspect);
    let vp = proj * view;
    let cam_pos = scene.camera.eye_position();

    let project_pt = |p: Vec3| -> Option<(f64, f64, f32)> {
        let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
        if clip.w <= 0.05 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if ndc.z < 0.0 || ndc.z > 1.0 {
            return None;
        }
        let sx = ((ndc.x * 0.5 + 0.5) * w as f32) as f64;
        let sy = ((-ndc.y * 0.5 + 0.5) * h as f32) as f64;
        Some((sx, sy, clip.w))
    };

    if scene.show_grid {
        let grid_alpha = if scene.transparent_bg { "0.32" } else { "0.16" };
        ctx.set_line_width(1.0);
        for i in -4..=4 {
            let v = i as f32 * 0.4;
            let stroke_z = if i == 0 {
                "rgba(59, 130, 246, 0.48)".to_string()
            } else {
                format!("rgba(148, 163, 184, {grid_alpha})")
            };
            ctx.set_stroke_style_str(&stroke_z);
            if let (Some(a), Some(b)) = (
                project_pt(Vec3::new(v, 0.0, -1.6)),
                project_pt(Vec3::new(v, 0.0, 1.6)),
            ) {
                ctx.begin_path();
                ctx.move_to(a.0, a.1);
                ctx.line_to(b.0, b.1);
                ctx.stroke();
            }
            let stroke_x = if i == 0 {
                "rgba(239, 68, 68, 0.48)".to_string()
            } else {
                format!("rgba(148, 163, 184, {grid_alpha})")
            };
            ctx.set_stroke_style_str(&stroke_x);
            if let (Some(a), Some(b)) = (
                project_pt(Vec3::new(-1.6, 0.0, v)),
                project_pt(Vec3::new(1.6, 0.0, v)),
            ) {
                ctx.begin_path();
                ctx.move_to(a.0, a.1);
                ctx.line_to(b.0, b.1);
                ctx.stroke();
            }
        }
    }

    if let Some(mesh) = &scene.mesh {
        let light_dir = Vec3::new(0.45, 0.85, 0.55).normalize();
        struct DrawTri {
            pts: [(f64, f64); 3],
            depth: f32,
            rgb: [u8; 3],
        }
        let tri_total = mesh.indices.len() / 3;
        let mut tris = Vec::with_capacity(tri_total.min(6000));
        let step = (tri_total / 6000).max(1);
        for tri_idx in (0..tri_total).step_by(step) {
            let base = tri_idx * 3;
            let (Some(v0), Some(v1), Some(v2)) = (
                mesh.vertices.get(mesh.indices[base] as usize),
                mesh.vertices.get(mesh.indices[base + 1] as usize),
                mesh.vertices.get(mesh.indices[base + 2] as usize),
            ) else {
                continue;
            };
            let p0 = Vec3::from(v0.position);
            let p1 = Vec3::from(v1.position);
            let p2 = Vec3::from(v2.position);
            let n = (p1 - p0).cross(p2 - p0);
            let len = n.length();
            if len < 1e-6 {
                continue;
            }
            let norm = n / len;
            let centroid = (p0 + p1 + p2) * (1.0 / 3.0);
            let view_dir = (cam_pos - centroid).normalize_or_zero();
            if !scene.wireframe && norm.dot(view_dir) <= -0.02 {
                continue;
            }
            let (Some(s0), Some(s1), Some(s2)) = (project_pt(p0), project_pt(p1), project_pt(p2))
            else {
                continue;
            };

            let n_dot_l = norm.dot(light_dir).max(0.0);
            let half_vec = (light_dir + view_dir).normalize_or_zero();
            let spec = norm.dot(half_vec).max(0.0).powf(24.0) * 0.25;
            let hemi = 0.18 + 0.12 * (norm.y * 0.5 + 0.5);
            let rim = (1.0 - norm.dot(view_dir).abs()).powf(2.5) * 0.14;
            let shade = (hemi + 0.70 * n_dot_l + spec + rim).clamp(0.0, 1.15);
            let base_c = mesh.material.base_color;
            let vc = [
                (v0.color[0] + v1.color[0] + v2.color[0]) / 3.0,
                (v0.color[1] + v1.color[1] + v2.color[1]) / 3.0,
                (v0.color[2] + v1.color[2] + v2.color[2]) / 3.0,
            ];
            let r = ((base_c[0] * vc[0] * shade + spec * 0.35).clamp(0.0, 1.0) * 255.0) as u8;
            let g = ((base_c[1] * vc[1] * shade + spec * 0.35).clamp(0.0, 1.0) * 255.0) as u8;
            let b = ((base_c[2] * vc[2] * shade + spec * 0.35).clamp(0.0, 1.0) * 255.0) as u8;

            tris.push(DrawTri {
                pts: [(s0.0, s0.1), (s1.0, s1.1), (s2.0, s2.1)],
                depth: (s0.2 + s1.2 + s2.2) / 3.0,
                rgb: [r, g, b],
            });
        }

        tris.sort_by(|a, b| {
            b.depth
                .partial_cmp(&a.depth)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        for t in tris {
            ctx.begin_path();
            ctx.move_to(t.pts[0].0, t.pts[0].1);
            ctx.line_to(t.pts[1].0, t.pts[1].1);
            ctx.line_to(t.pts[2].0, t.pts[2].1);
            ctx.close_path();
            if scene.wireframe {
                ctx.set_stroke_style_str(&format!("rgb({},{},{})", t.rgb[0], t.rgb[1], t.rgb[2]));
                ctx.set_line_width(1.0);
                ctx.stroke();
            } else {
                ctx.set_fill_style_str(&format!("rgb({},{},{})", t.rgb[0], t.rgb[1], t.rgb[2]));
                ctx.fill();
            }
        }

        let stats = mesh.stats();
        ctx.set_fill_style_str("rgba(15, 23, 42, 0.72)");
        ctx.fill_rect(8.0, 8.0, (w - 16.0).min(520.0), 26.0);
        ctx.set_fill_style_str("#e2e8f0");
        ctx.set_font("12px system-ui, sans-serif");
        let hud = format!(
            "{} | {} verts | {} tris | {:.2}m",
            scene.status_label, stats.vertex_count, stats.triangle_count, scene.camera.distance
        );
        let _ = ctx.fill_text(&hud, 14.0, 25.0);
    }
}
