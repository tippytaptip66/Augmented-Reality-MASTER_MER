pub mod generators;
pub mod isosurface;
pub mod qem;

use ar_core::{ArError, ArResult};
use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;

pub use generators::{
    generate_logo_mesh_from_raster, generate_logo_mesh_from_svg, generate_photo_frame_mesh,
    generate_portal_mesh, generate_text_mesh,
};
pub use isosurface::extract_isosurface;
pub use qem::{optimize_mesh_cache, simplify_qem};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, Serialize, Deserialize)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub tangent: [f32; 4],
}

impl Default for MeshVertex {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialSpec {
    pub name: String,
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub double_sided: bool,
    pub albedo_png: Option<Vec<u8>>,
}

impl Default for MaterialSpec {
    fn default() -> Self {
        Self {
            name: "default".to_string(),
            base_color: [0.85, 0.87, 0.9, 1.0],
            metallic: 0.05,
            roughness: 0.65,
            double_sided: false,
            albedo_png: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshData {
    pub name: String,
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub material: MaterialSpec,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BoundingBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BoundingSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshStats {
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub connected_components: usize,
    pub boundary_edges: usize,
    pub hole_loops: usize,
    pub has_uvs: bool,
    pub bounds: BoundingBox,
    pub sphere: BoundingSphere,
}

impl MeshData {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            material: MaterialSpec::default(),
            warnings: Vec::new(),
        }
    }

    pub fn bounds(&self) -> BoundingBox {
        if self.vertices.is_empty() {
            return BoundingBox {
                min: [0.0; 3],
                max: [0.0; 3],
            };
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in &self.vertices {
            for k in 0..3 {
                min[k] = min[k].min(v.position[k]);
                max[k] = max[k].max(v.position[k]);
            }
        }
        BoundingBox { min, max }
    }

    pub fn bounding_sphere(&self) -> BoundingSphere {
        let bb = self.bounds();
        let min = Vec3::from(bb.min);
        let max = Vec3::from(bb.max);
        let center = 0.5 * (min + max);
        let radius = self
            .vertices
            .iter()
            .map(|v| (Vec3::from(v.position) - center).length())
            .fold(0.0_f32, f32::max);
        BoundingSphere {
            center: center.to_array(),
            radius,
        }
    }

    pub fn stats(&self) -> MeshStats {
        let components = connected_component_count(self.vertices.len(), &self.indices);
        let (boundary_edges, hole_loops) = detect_boundary_holes(&self.indices);
        let has_uvs = self
            .vertices
            .iter()
            .any(|v| v.uv[0].abs() > 1e-6 || v.uv[1].abs() > 1e-6);
        MeshStats {
            vertex_count: self.vertices.len(),
            triangle_count: self.indices.len() / 3,
            connected_components: components,
            boundary_edges,
            hole_loops,
            has_uvs,
            bounds: self.bounds(),
            sphere: self.bounding_sphere(),
        }
    }

    pub fn remove_degenerate_triangles(&mut self) {
        let mut clean = Vec::with_capacity(self.indices.len());
        for tri in self.indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
            if i0 == i1 || i1 == i2 || i0 == i2 {
                continue;
            }
            if let (Some(v0), Some(v1), Some(v2)) = (
                self.vertices.get(i0 as usize),
                self.vertices.get(i1 as usize),
                self.vertices.get(i2 as usize),
            ) {
                let p0 = Vec3::from(v0.position);
                let p1 = Vec3::from(v1.position);
                let p2 = Vec3::from(v2.position);
                if (p1 - p0).cross(p2 - p0).length_squared() > 1e-16 {
                    clean.push(i0);
                    clean.push(i1);
                    clean.push(i2);
                }
            }
        }
        self.indices = clean;
    }

    pub fn deduplicate_vertices(&mut self, eps: f32) {
        let inv = 1.0 / eps.max(1e-6);
        let mut map: HashMap<(i64, i64, i64, i32, i32), u32> = HashMap::new();
        let mut new_verts = Vec::with_capacity(self.vertices.len());
        let mut remap = Vec::with_capacity(self.vertices.len());

        for v in &self.vertices {
            let key = (
                (v.position[0] * inv).round() as i64,
                (v.position[1] * inv).round() as i64,
                (v.position[2] * inv).round() as i64,
                (v.uv[0] * 1024.0).round() as i32,
                (v.uv[1] * 1024.0).round() as i32,
            );
            let idx = *map.entry(key).or_insert_with(|| {
                let next = new_verts.len() as u32;
                new_verts.push(*v);
                next
            });
            remap.push(idx);
        }

        for idx in &mut self.indices {
            if let Some(&mapped) = remap.get(*idx as usize) {
                *idx = mapped;
            }
        }
        self.vertices = new_verts;
        self.remove_degenerate_triangles();
    }

    pub fn compute_normals(&mut self) {
        for v in &mut self.vertices {
            v.normal = [0.0, 0.0, 0.0];
        }
        for tri in self.indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 >= self.vertices.len() || i1 >= self.vertices.len() || i2 >= self.vertices.len() {
                continue;
            }
            let p0 = Vec3::from(self.vertices[i0].position);
            let p1 = Vec3::from(self.vertices[i1].position);
            let p2 = Vec3::from(self.vertices[i2].position);
            let n = (p1 - p0).cross(p2 - p0);
            for idx in [i0, i1, i2] {
                let cur = Vec3::from(self.vertices[idx].normal) + n;
                self.vertices[idx].normal = cur.to_array();
            }
        }
        for v in &mut self.vertices {
            let n = Vec3::from(v.normal);
            v.normal = if n.length_squared() > 1e-12 {
                n.normalize().to_array()
            } else {
                [0.0, 1.0, 0.0]
            };
        }
    }

    pub fn compute_tangents(&mut self) {
        let mut tan1 = vec![Vec3::ZERO; self.vertices.len()];
        let mut tan2 = vec![Vec3::ZERO; self.vertices.len()];
        for tri in self.indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 >= self.vertices.len() || i1 >= self.vertices.len() || i2 >= self.vertices.len() {
                continue;
            }
            let p0 = Vec3::from(self.vertices[i0].position);
            let p1 = Vec3::from(self.vertices[i1].position);
            let p2 = Vec3::from(self.vertices[i2].position);
            let w0 = Vec2::from(self.vertices[i0].uv);
            let w1 = Vec2::from(self.vertices[i1].uv);
            let w2 = Vec2::from(self.vertices[i2].uv);
            let e1 = p1 - p0;
            let e2 = p2 - p0;
            let d1 = w1 - w0;
            let d2 = w2 - w0;
            let denom = d1.x * d2.y - d2.x * d1.y;
            if denom.abs() < 1e-10 {
                continue;
            }
            let r = 1.0 / denom;
            let sdir = (e1 * d2.y - e2 * d1.y) * r;
            let tdir = (e2 * d1.x - e1 * d2.x) * r;
            for idx in [i0, i1, i2] {
                tan1[idx] += sdir;
                tan2[idx] += tdir;
            }
        }
        for (i, v) in self.vertices.iter_mut().enumerate() {
            let n = Vec3::from(v.normal).normalize_or_zero();
            let t = tan1[i];
            let ortho = (t - n * n.dot(t)).normalize_or(Vec3::X);
            let w = if n.cross(t).dot(tan2[i]) < 0.0 {
                -1.0
            } else {
                1.0
            };
            v.tangent = Vec4::new(ortho.x, ortho.y, ortho.z, w).to_array();
        }
    }

    /// Normalize model center onto ground plane Y=0 and fit max extent within target_meters.
    pub fn normalize_to_unit_y_up(&mut self, target_max_extent: f32) {
        if self.vertices.is_empty() {
            return;
        }
        let bb = self.bounds();
        let min = Vec3::from(bb.min);
        let max = Vec3::from(bb.max);
        let ext = max - min;
        let max_dim = ext.x.max(ext.y).max(ext.z).max(1e-5);
        let scale = target_max_extent / max_dim;
        let center_xz = Vec3::new(0.5 * (min.x + max.x), min.y, 0.5 * (min.z + max.z));
        for v in &mut self.vertices {
            let p = (Vec3::from(v.position) - center_xz) * scale;
            v.position = p.to_array();
        }
    }

    /// Simple fan-based hole cap repair for small boundary loops.
    pub fn repair_small_holes(&mut self, max_loop_len: usize) -> usize {
        let loops = find_boundary_loops(&self.indices);
        let mut repaired = 0;
        for loop_verts in loops {
            if loop_verts.len() >= 3 && loop_verts.len() <= max_loop_len {
                let mut centroid = Vec3::ZERO;
                for &vi in &loop_verts {
                    if let Some(v) = self.vertices.get(vi as usize) {
                        centroid += Vec3::from(v.position);
                    }
                }
                centroid /= loop_verts.len() as f32;
                let center_idx = self.vertices.len() as u32;
                self.vertices.push(MeshVertex {
                    position: centroid.to_array(),
                    ..Default::default()
                });
                for w in 0..loop_verts.len() {
                    let a = loop_verts[w];
                    let b = loop_verts[(w + 1) % loop_verts.len()];
                    self.indices.push(b);
                    self.indices.push(a);
                    self.indices.push(center_idx);
                }
                repaired += 1;
            }
        }
        if repaired > 0 {
            self.compute_normals();
        }
        repaired
    }

    pub fn generate_lods(&self) -> Vec<MeshData> {
        let tri_count = self.indices.len() / 3;
        let mut lods = vec![self.clone()];
        if tri_count > 400 {
            lods.push(simplify_qem(self, (tri_count / 2).max(100)));
        }
        if tri_count > 1000 {
            lods.push(simplify_qem(self, (tri_count / 4).max(100)));
        }
        lods
    }
}

pub fn connected_component_count(vertex_count: usize, indices: &[u32]) -> usize {
    if vertex_count == 0 || indices.is_empty() {
        return 0;
    }
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); vertex_count];
    let mut active = vec![false; vertex_count];
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if a < vertex_count && b < vertex_count && c < vertex_count {
            active[a] = true;
            active[b] = true;
            active[c] = true;
            adj[a].extend([b, c]);
            adj[b].extend([a, c]);
            adj[c].extend([a, b]);
        }
    }
    let mut visited = vec![false; vertex_count];
    let mut components = 0;
    let mut q = VecDeque::new();
    for start in 0..vertex_count {
        if active[start] && !visited[start] {
            components += 1;
            visited[start] = true;
            q.push_back(start);
            while let Some(u) = q.pop_front() {
                for &v in &adj[u] {
                    if !visited[v] {
                        visited[v] = true;
                        q.push_back(v);
                    }
                }
            }
        }
    }
    components
}

pub fn detect_boundary_holes(indices: &[u32]) -> (usize, usize) {
    let mut directed: HashSet<(u32, u32)> = HashSet::new();
    for tri in indices.chunks_exact(3) {
        directed.insert((tri[0], tri[1]));
        directed.insert((tri[1], tri[2]));
        directed.insert((tri[2], tri[0]));
    }
    let boundary: Vec<(u32, u32)> = directed
        .iter()
        .copied()
        .filter(|&(a, b)| !directed.contains(&(b, a)))
        .collect();
    let loops = find_boundary_loops(indices).len();
    (boundary.len(), loops)
}

fn find_boundary_loops(indices: &[u32]) -> Vec<Vec<u32>> {
    let mut directed: HashSet<(u32, u32)> = HashSet::new();
    for tri in indices.chunks_exact(3) {
        directed.insert((tri[0], tri[1]));
        directed.insert((tri[1], tri[2]));
        directed.insert((tri[2], tri[0]));
    }
    let mut next_map: HashMap<u32, u32> = HashMap::new();
    for &(a, b) in &directed {
        if !directed.contains(&(b, a)) {
            next_map.insert(a, b);
        }
    }
    let mut visited = HashSet::new();
    let mut loops = Vec::new();
    for &start in next_map.keys() {
        if visited.contains(&start) {
            continue;
        }
        let mut loop_v = Vec::new();
        let mut cur = start;
        while !visited.contains(&cur) {
            visited.insert(cur);
            loop_v.push(cur);
            if let Some(&nx) = next_map.get(&cur) {
                cur = nx;
                if cur == start {
                    loops.push(loop_v);
                    break;
                }
            } else {
                break;
            }
        }
    }
    loops
}

/// Load a 3D mesh from bytes given its filename extension (GLB, glTF, OBJ, STL, PLY, X3D, or ZIP).
pub fn load_mesh_bytes(filename: &str, data: &[u8]) -> ArResult<MeshData> {
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    match ext.as_str() {
        "glb" | "gltf" => load_gltf_bytes(filename, data),
        "obj" => load_obj_bytes(filename, data),
        "stl" => load_stl_bytes(filename, data),
        "ply" => load_ply_bytes(filename, data),
        "x3d" => load_x3d_bytes(filename, data),
        #[cfg(not(target_arch = "wasm32"))]
        "zip" => load_zip_mesh_bytes(filename, data),
        "fbx" => Err(ArError::UnsupportedMediaType(
            "FBX requires external FBX2glTF adapter; convert to GLB/OBJ/PLY/STL for native processing".to_string(),
        )),
        _ => Err(ArError::UnsupportedMediaType(format!(
            "unsupported 3D mesh format: .{ext}"
        ))),
    }
}

fn load_gltf_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    let (doc, buffers, images) = gltf::import_slice(data)
        .map_err(|e| ArError::UnsupportedMediaType(format!("gltf parse failed: {e}")))?;
    let mut mesh = MeshData::new(name);

    for m in doc.meshes() {
        for prim in m.primitives() {
            let reader = prim.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
            let Some(pos_iter) = reader.read_positions() else {
                continue;
            };
            let base = mesh.vertices.len() as u32;
            let positions: Vec<[f32; 3]> = pos_iter.collect();
            let normals: Vec<[f32; 3]> = reader
                .read_normals()
                .map(|it| it.collect())
                .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions.len()]);
            let uvs: Vec<[f32; 2]> = reader
                .read_tex_coords(0)
                .map(|tc| tc.into_f32().collect())
                .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);
            let colors: Vec<[f32; 4]> = reader
                .read_colors(0)
                .map(|c| c.into_rgba_f32().collect())
                .unwrap_or_else(|| vec![[1.0, 1.0, 1.0, 1.0]; positions.len()]);

            for i in 0..positions.len() {
                mesh.vertices.push(MeshVertex {
                    position: positions[i],
                    normal: *normals.get(i).unwrap_or(&[0.0, 1.0, 0.0]),
                    uv: *uvs.get(i).unwrap_or(&[0.0, 0.0]),
                    color: *colors.get(i).unwrap_or(&[1.0, 1.0, 1.0, 1.0]),
                    tangent: [1.0, 0.0, 0.0, 1.0],
                });
            }

            if let Some(ind_reader) = reader.read_indices() {
                for idx in ind_reader.into_u32() {
                    mesh.indices.push(base + idx);
                }
            } else {
                for i in 0..positions.len() as u32 {
                    mesh.indices.push(base + i);
                }
            }

            let mat = prim.material();
            let pbr = mat.pbr_metallic_roughness();
            mesh.material.base_color = pbr.base_color_factor();
            mesh.material.metallic = pbr.metallic_factor();
            mesh.material.roughness = pbr.roughness_factor();
            mesh.material.double_sided = mat.double_sided();
            if let Some(tex_info) = pbr.base_color_texture()
                && let Some(img_data) = images.get(tex_info.texture().source().index())
                && let Ok(png) = encode_gltf_image_png(img_data)
            {
                mesh.material.albedo_png = Some(png);
            }
            if mat.normal_texture().is_some() || mat.emissive_factor() != [0.0, 0.0, 0.0] {
                mesh.warnings.push(
                    "Material has normal/emissive maps; preserved on glTF metadata where supported"
                        .to_string(),
                );
            }
        }
    }
    if mesh.vertices.is_empty() {
        return Err(ArError::Validation(
            "glTF/GLB contains no triangle primitives".to_string(),
        ));
    }
    if mesh
        .vertices
        .iter()
        .all(|v| Vec3::from(v.normal).length_squared() < 1e-6)
    {
        mesh.compute_normals();
    }
    mesh.compute_tangents();
    Ok(mesh)
}

fn encode_gltf_image_png(img: &gltf::image::Data) -> ArResult<Vec<u8>> {
    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, Rgba};
    let dyn_img = match img.format {
        gltf::image::Format::R8G8B8 => {
            let buf: ImageBuffer<Rgb<u8>, Vec<u8>> =
                ImageBuffer::from_raw(img.width, img.height, img.pixels.clone())
                    .ok_or_else(|| ArError::Processing("invalid RGB buffer".to_string()))?;
            DynamicImage::ImageRgb8(buf)
        }
        gltf::image::Format::R8G8B8A8 => {
            let buf: ImageBuffer<Rgba<u8>, Vec<u8>> =
                ImageBuffer::from_raw(img.width, img.height, img.pixels.clone())
                    .ok_or_else(|| ArError::Processing("invalid RGBA buffer".to_string()))?;
            DynamicImage::ImageRgba8(buf)
        }
        _ => {
            return Err(ArError::UnsupportedMediaType(
                "unsupported glTF texture pixel format".to_string(),
            ));
        }
    };
    let mut out = Vec::new();
    dyn_img
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    Ok(out)
}

fn load_obj_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    let mut reader = Cursor::new(data);
    let (models, _materials) = tobj::load_obj_buf(
        &mut reader,
        &tobj::LoadOptions {
            triangulate: true,
            single_index: true,
            ..Default::default()
        },
        |_| Err(tobj::LoadError::OpenFileFailed),
    )
    .map_err(|e| ArError::UnsupportedMediaType(format!("OBJ parse failed: {e}")))?;

    let mut mesh = MeshData::new(name);
    for model in models {
        let m = model.mesh;
        let base = mesh.vertices.len() as u32;
        let vcount = m.positions.len() / 3;
        for i in 0..vcount {
            let pos = [
                m.positions[i * 3],
                m.positions[i * 3 + 1],
                m.positions[i * 3 + 2],
            ];
            let norm = if m.normals.len() >= (i + 1) * 3 {
                [m.normals[i * 3], m.normals[i * 3 + 1], m.normals[i * 3 + 2]]
            } else {
                [0.0, 1.0, 0.0]
            };
            let uv = if m.texcoords.len() >= (i + 1) * 2 {
                [m.texcoords[i * 2], 1.0 - m.texcoords[i * 2 + 1]]
            } else {
                [0.0, 0.0]
            };
            mesh.vertices.push(MeshVertex {
                position: pos,
                normal: norm,
                uv,
                color: [1.0, 1.0, 1.0, 1.0],
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
        for idx in m.indices {
            mesh.indices.push(base + idx);
        }
    }
    if mesh.vertices.is_empty() {
        return Err(ArError::Validation("OBJ contains no vertices".to_string()));
    }
    mesh.compute_normals();
    mesh.compute_tangents();
    Ok(mesh)
}

fn load_stl_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    let mut cursor = Cursor::new(data);
    let stl = stl_io::read_stl(&mut cursor)
        .map_err(|e| ArError::UnsupportedMediaType(format!("STL parse failed: {e}")))?;
    let mut mesh = MeshData::new(name);
    for v in &stl.vertices {
        mesh.vertices.push(MeshVertex {
            position: [v[0], v[1], v[2]],
            ..Default::default()
        });
    }
    for f in &stl.faces {
        mesh.indices.push(f.vertices[0] as u32);
        mesh.indices.push(f.vertices[1] as u32);
        mesh.indices.push(f.vertices[2] as u32);
    }
    mesh.compute_normals();
    Ok(mesh)
}

fn load_ply_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    use ply_rs::parser::Parser;
    use ply_rs::ply::{DefaultElement, Property};

    let mut cursor = Cursor::new(data);
    let parser = Parser::<DefaultElement>::new();
    let ply = parser
        .read_ply(&mut cursor)
        .map_err(|e| ArError::UnsupportedMediaType(format!("PLY parse failed: {e}")))?;
    let mut mesh = MeshData::new(name);

    if let Some(verts) = ply.payload.get("vertex") {
        for el in verts {
            let x = prop_f32(el.get("x")).unwrap_or(0.0);
            let y = prop_f32(el.get("y")).unwrap_or(0.0);
            let z = prop_f32(el.get("z")).unwrap_or(0.0);
            let nx = prop_f32(el.get("nx")).unwrap_or(0.0);
            let ny = prop_f32(el.get("ny")).unwrap_or(1.0);
            let nz = prop_f32(el.get("nz")).unwrap_or(0.0);
            let r = prop_u8_norm(el.get("red")).unwrap_or(1.0);
            let g = prop_u8_norm(el.get("green")).unwrap_or(1.0);
            let b = prop_u8_norm(el.get("blue")).unwrap_or(1.0);
            mesh.vertices.push(MeshVertex {
                position: [x, y, z],
                normal: [nx, ny, nz],
                uv: [0.0, 0.0],
                color: [r, g, b, 1.0],
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
    }

    if let Some(faces) = ply.payload.get("face") {
        for el in faces {
            let list_prop = el.get("vertex_indices").or_else(|| el.get("vertex_index"));
            if let Some(Property::ListInt(ids)) = list_prop
                && ids.len() >= 3
            {
                for k in 1..(ids.len() - 1) {
                    mesh.indices.push(ids[0] as u32);
                    mesh.indices.push(ids[k] as u32);
                    mesh.indices.push(ids[k + 1] as u32);
                }
            } else if let Some(Property::ListUInt(ids)) = list_prop
                && ids.len() >= 3
            {
                for k in 1..(ids.len() - 1) {
                    mesh.indices.push(ids[0]);
                    mesh.indices.push(ids[k]);
                    mesh.indices.push(ids[k + 1]);
                }
            }
        }
    }
    if mesh.vertices.is_empty() {
        return Err(ArError::Validation("PLY contains no vertices".to_string()));
    }
    if !mesh.indices.is_empty() {
        mesh.compute_normals();
    }
    Ok(mesh)
}

fn prop_f32(p: Option<&ply_rs::ply::Property>) -> Option<f32> {
    use ply_rs::ply::Property;
    match p? {
        Property::Float(v) => Some(*v),
        Property::Double(v) => Some(*v as f32),
        _ => None,
    }
}

fn prop_u8_norm(p: Option<&ply_rs::ply::Property>) -> Option<f32> {
    use ply_rs::ply::Property;
    match p? {
        Property::UChar(v) => Some(*v as f32 / 255.0),
        Property::Float(v) => Some(*v),
        _ => None,
    }
}

fn load_x3d_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    let text = std::str::from_utf8(data)
        .map_err(|_| ArError::UnsupportedMediaType("X3D must be UTF-8 XML".to_string()))?;
    let doc = roxmltree::Document::parse(text)
        .map_err(|e| ArError::UnsupportedMediaType(format!("X3D XML parse failed: {e}")))?;
    let mut mesh = MeshData::new(name);
    for node in doc.descendants() {
        if node.has_tag_name("Coordinate")
            && let Some(pts) = node.attribute("point")
        {
            let nums: Vec<f32> = pts
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(|s| s.parse::<f32>().ok())
                .collect();
            for chunk in nums.chunks_exact(3) {
                mesh.vertices.push(MeshVertex {
                    position: [chunk[0], chunk[1], chunk[2]],
                    ..Default::default()
                });
            }
        }
        if node.has_tag_name("IndexedFaceSet")
            && let Some(idx_str) = node.attribute("coordIndex")
        {
            let mut poly = Vec::new();
            for tok in idx_str.split(|c: char| c.is_whitespace() || c == ',') {
                if let Ok(v) = tok.parse::<i32>() {
                    if v < 0 {
                        if poly.len() >= 3 {
                            for k in 1..(poly.len() - 1) {
                                mesh.indices.push(poly[0]);
                                mesh.indices.push(poly[k]);
                                mesh.indices.push(poly[k + 1]);
                            }
                        }
                        poly.clear();
                    } else {
                        poly.push(v as u32);
                    }
                }
            }
        }
    }
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Err(ArError::Validation(
            "X3D contains no IndexedFaceSet geometry".to_string(),
        ));
    }
    mesh.compute_normals();
    Ok(mesh)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_zip_mesh_bytes(name: &str, data: &[u8]) -> ArResult<MeshData> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .map_err(|e| ArError::UnsupportedMediaType(format!("invalid ZIP bundle: {e}")))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| ArError::Processing(e.to_string()))?;
        let entry_name = entry
            .name()
            .map_err(|e| ArError::UnsupportedMediaType(format!("invalid zip entry name: {e}")))?
            .to_string();
        if entry_name.contains("..") {
            return Err(ArError::Validation("unsafe archive path".to_string()));
        }
        let lower = entry_name.to_lowercase();
        if lower.ends_with(".glb")
            || lower.ends_with(".obj")
            || lower.ends_with(".stl")
            || lower.ends_with(".ply")
        {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| ArError::Processing(e.to_string()))?;
            return load_mesh_bytes(&entry_name, &buf);
        }
    }
    Err(ArError::Validation(format!(
        "ZIP archive {name} contains no supported mesh (.glb/.obj/.stl/.ply)"
    )))
}
