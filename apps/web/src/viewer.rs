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
    pub status_label: String,
}

impl Default for PreviewScene {
    fn default() -> Self {
        Self {
            mesh: ar_mesh::generate_text_mesh("AR", None, 0.2, 0.015, [0.24, 0.56, 0.98, 1.0]).ok(),
            camera: OrbitCamera::default(),
            wireframe: false,
            show_grid: true,
            status_label: "Default Procedural Anchor Mesh".to_string(),
        }
    }
}

/// Interactive WASM 3D preview renderer using `ar_renderer::OrbitCamera`, backface culling,
/// painter depth sorting, and Blinn-Phong directional shading over `<canvas>`.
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

    ctx.set_fill_style_str("#04070f");
    ctx.fill_rect(0.0, 0.0, w, h);

    let view = scene.camera.view_matrix();
    let proj = scene.camera.proj_matrix(aspect);
    let vp = proj * view;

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
        ctx.set_stroke_style_str("rgba(148, 163, 184, 0.16)");
        ctx.set_line_width(1.0);
        for i in -4..=4 {
            let v = i as f32 * 0.4;
            if let (Some(a), Some(b)) = (
                project_pt(Vec3::new(v, 0.0, -1.6)),
                project_pt(Vec3::new(v, 0.0, 1.6)),
            ) {
                ctx.begin_path();
                ctx.move_to(a.0, a.1);
                ctx.line_to(b.0, b.1);
                ctx.stroke();
            }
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
        let mut tris = Vec::with_capacity(mesh.indices.len() / 3);
        let step = ((mesh.indices.len() / 3) / 4500).max(1);
        for tri_idx in (0..mesh.indices.len() / 3).step_by(step) {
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
            let (Some(s0), Some(s1), Some(s2)) = (project_pt(p0), project_pt(p1), project_pt(p2))
            else {
                continue;
            };

            let n = (p1 - p0).cross(p2 - p0);
            let len = n.length();
            if len < 1e-6 {
                continue;
            }
            let norm = n / len;
            let n_dot_l = norm.dot(light_dir).max(0.0);
            let ambient = 0.26_f32;
            let shade = (ambient + 0.74 * n_dot_l).clamp(0.0, 1.0);
            let base_c = mesh.material.base_color;
            let vc = v0.color;
            let r = ((base_c[0] * vc[0] * shade).clamp(0.0, 1.0) * 255.0) as u8;
            let g = ((base_c[1] * vc[1] * shade).clamp(0.0, 1.0) * 255.0) as u8;
            let b = ((base_c[2] * vc[2] * shade).clamp(0.0, 1.0) * 255.0) as u8;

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

        ctx.set_fill_style_str("#94a3b8");
        ctx.set_font("12px system-ui, sans-serif");
        let stats = mesh.stats();
        let hud = format!(
            "{} | Verts: {} | Tris: {} | CamDist: {:.2}m",
            scene.status_label, stats.vertex_count, stats.triangle_count, scene.camera.distance
        );
        let _ = ctx.fill_text(&hud, 14.0, h - 14.0);
    }
}
