use crate::{MeshData, MeshVertex};
use glam::{Mat4, Vec3, Vec4};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]); // Symmetric 4x4 stored as upper triangle

impl Quadric {
    fn from_plane(a: f64, b: f64, c: f64, d: f64) -> Self {
        Self([
            a * a,
            a * b,
            a * c,
            a * d,
            b * b,
            b * c,
            b * d,
            c * c,
            c * d,
            d * d,
        ])
    }

    fn add(&self, o: &Self) -> Self {
        let mut out = [0.0; 10];
        for i in 0..10 {
            out[i] = self.0[i] + o.0[i];
        }
        Self(out)
    }

    fn evaluate(&self, p: Vec3) -> f64 {
        let x = p.x as f64;
        let y = p.y as f64;
        let z = p.z as f64;
        let q = &self.0;
        (q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9])
            .max(0.0)
    }

    fn optimal_point(&self, v1: Vec3, v2: Vec3) -> (Vec3, f64) {
        let q = &self.0;
        let m = Mat4::from_cols(
            Vec4::new(q[0] as f32, q[1] as f32, q[2] as f32, 0.0),
            Vec4::new(q[1] as f32, q[4] as f32, q[5] as f32, 0.0),
            Vec4::new(q[2] as f32, q[5] as f32, q[7] as f32, 0.0),
            Vec4::new(q[3] as f32, q[6] as f32, q[8] as f32, 1.0),
        );
        if m.determinant().abs() > 1e-6 {
            let p4 = m.inverse() * Vec4::new(0.0, 0.0, 0.0, 1.0);
            let p = p4.truncate();
            if p.is_finite() {
                return (p, self.evaluate(p));
            }
        }
        let mid = 0.5 * (v1 + v2);
        let c1 = self.evaluate(v1);
        let c2 = self.evaluate(v2);
        let cm = self.evaluate(mid);
        if cm <= c1 && cm <= c2 {
            (mid, cm)
        } else if c1 <= c2 {
            (v1, c1)
        } else {
            (v2, c2)
        }
    }
}

#[derive(Clone, Copy)]
struct EdgeCollapse {
    cost: f64,
    v1: usize,
    v2: usize,
    target_pos: Vec3,
    epoch: u32,
}

impl PartialEq for EdgeCollapse {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost
    }
}
impl Eq for EdgeCollapse {}
impl PartialOrd for EdgeCollapse {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for EdgeCollapse {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap via reversed comparison
        other
            .cost
            .partial_cmp(&self.cost)
            .unwrap_or(Ordering::Equal)
    }
}

/// Garland-Heckbert Quadric Error Metrics (QEM) mesh decimation implemented natively in pure Rust.
pub fn simplify_qem(mesh: &MeshData, target_triangles: usize) -> MeshData {
    let orig_tris = mesh.indices.len() / 3;
    if orig_tris <= target_triangles || mesh.vertices.is_empty() {
        return mesh.clone();
    }

    let n_verts = mesh.vertices.len();
    let mut positions: Vec<Vec3> = mesh
        .vertices
        .iter()
        .map(|v| Vec3::from(v.position))
        .collect();
    let mut uvs: Vec<[f32; 2]> = mesh.vertices.iter().map(|v| v.uv).collect();
    let mut colors: Vec<[f32; 4]> = mesh.vertices.iter().map(|v| v.color).collect();
    let mut quadrics = vec![Quadric::default(); n_verts];

    let mut tris: Vec<[usize; 3]> = mesh
        .indices
        .chunks_exact(3)
        .map(|t| [t[0] as usize, t[1] as usize, t[2] as usize])
        .collect();
    let mut tri_alive = vec![true; tris.len()];
    let mut vert_alive = vec![true; n_verts];
    let mut vert_epoch = vec![0_u32; n_verts];
    let mut vert_tris: Vec<Vec<usize>> = vec![Vec::new(); n_verts];

    for (ti, t) in tris.iter().enumerate() {
        if t[0] >= n_verts || t[1] >= n_verts || t[2] >= n_verts {
            tri_alive[ti] = false;
            continue;
        }
        let p0 = positions[t[0]];
        let p1 = positions[t[1]];
        let p2 = positions[t[2]];
        let normal = (p1 - p0).cross(p2 - p0);
        let len = normal.length();
        if len < 1e-10 {
            tri_alive[ti] = false;
            continue;
        }
        let n = normal / len;
        let d = -n.dot(p0);
        let q = Quadric::from_plane(n.x as f64, n.y as f64, n.z as f64, d as f64);
        for &vi in t {
            quadrics[vi] = quadrics[vi].add(&q);
            vert_tris[vi].push(ti);
        }
    }

    let mut edges_seen: HashSet<(usize, usize)> = HashSet::new();
    let mut heap = BinaryHeap::new();
    for (ti, t) in tris.iter().enumerate() {
        if !tri_alive[ti] {
            continue;
        }
        for e in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let key = if e.0 < e.1 { (e.0, e.1) } else { (e.1, e.0) };
            if edges_seen.insert(key) {
                let q = quadrics[key.0].add(&quadrics[key.1]);
                let (pos, cost) = q.optimal_point(positions[key.0], positions[key.1]);
                heap.push(EdgeCollapse {
                    cost,
                    v1: key.0,
                    v2: key.1,
                    target_pos: pos,
                    epoch: 0,
                });
            }
        }
    }

    let mut alive_tri_count = tri_alive.iter().filter(|&&a| a).count();
    while alive_tri_count > target_triangles {
        let Some(top) = heap.pop() else { break };
        if !vert_alive[top.v1] || !vert_alive[top.v2] || vert_epoch[top.v1] != top.epoch {
            continue;
        }
        // Collapse v2 into v1
        positions[top.v1] = top.target_pos;
        uvs[top.v1] = [
            0.5 * (uvs[top.v1][0] + uvs[top.v2][0]),
            0.5 * (uvs[top.v1][1] + uvs[top.v2][1]),
        ];
        colors[top.v1] = [
            0.5 * (colors[top.v1][0] + colors[top.v2][0]),
            0.5 * (colors[top.v1][1] + colors[top.v2][1]),
            0.5 * (colors[top.v1][2] + colors[top.v2][2]),
            0.5 * (colors[top.v1][3] + colors[top.v2][3]),
        ];
        quadrics[top.v1] = quadrics[top.v1].add(&quadrics[top.v2]);
        vert_alive[top.v2] = false;
        vert_epoch[top.v1] += 1;

        let affected: Vec<usize> = vert_tris[top.v2].clone();
        for ti in affected {
            if !tri_alive[ti] {
                continue;
            }
            for v in &mut tris[ti] {
                if *v == top.v2 {
                    *v = top.v1;
                }
            }
            let t = tris[ti];
            if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                tri_alive[ti] = false;
                alive_tri_count = alive_tri_count.saturating_sub(1);
            } else {
                vert_tris[top.v1].push(ti);
            }
        }

        // Re-score incident edges of v1
        let mut neighbors = HashSet::new();
        for &ti in &vert_tris[top.v1] {
            if !tri_alive[ti] {
                continue;
            }
            for &vi in &tris[ti] {
                if vi != top.v1 && vert_alive[vi] {
                    neighbors.insert(vi);
                }
            }
        }
        for nb in neighbors {
            let q = quadrics[top.v1].add(&quadrics[nb]);
            let (pos, cost) = q.optimal_point(positions[top.v1], positions[nb]);
            heap.push(EdgeCollapse {
                cost,
                v1: top.v1,
                v2: nb,
                target_pos: pos,
                epoch: vert_epoch[top.v1],
            });
        }
    }

    let mut remap = vec![u32::MAX; n_verts];
    let mut out_verts = Vec::new();
    let mut out_indices = Vec::new();
    for (ti, t) in tris.iter().enumerate() {
        if !tri_alive[ti] {
            continue;
        }
        for &vi in t {
            if remap[vi] == u32::MAX {
                remap[vi] = out_verts.len() as u32;
                out_verts.push(MeshVertex {
                    position: positions[vi].to_array(),
                    uv: uvs[vi],
                    color: colors[vi],
                    ..Default::default()
                });
            }
            out_indices.push(remap[vi]);
        }
    }

    let mut out = MeshData {
        name: mesh.name.clone(),
        vertices: out_verts,
        indices: out_indices,
        material: mesh.material.clone(),
        warnings: mesh.warnings.clone(),
    };
    out.compute_normals();
    out.compute_tangents();
    out
}

/// Optimize vertex cache locality and optionally run meshopt simplification on native platforms.
pub fn optimize_mesh_cache(mesh: &MeshData, target_ratio: Option<f32>) -> MeshData {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if mesh.vertices.is_empty() || mesh.indices.is_empty() {
            return mesh.clone();
        }
        let mut out = mesh.clone();
        if let Some(ratio) = target_ratio {
            let target_idx =
                ((mesh.indices.len() as f32 * ratio.clamp(0.05, 1.0)) as usize / 3) * 3;
            let adapter = meshopt::VertexDataAdapter::new(
                bytemuck::cast_slice(&mesh.vertices),
                std::mem::size_of::<MeshVertex>(),
                0,
            )
            .ok();
            if let Some(va) = adapter {
                let simplified = meshopt::simplify(
                    &mesh.indices,
                    &va,
                    target_idx.max(12),
                    0.02,
                    meshopt::SimplifyOptions::None,
                    None,
                );
                if simplified.len() >= 3 {
                    out.indices = simplified;
                }
            }
        }
        let optimized = meshopt::optimize_vertex_cache(&out.indices, out.vertices.len());
        out.indices = optimized;
        out.compute_normals();
        out.compute_tangents();
        out
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(ratio) = target_ratio {
            let target_tris = ((mesh.indices.len() / 3) as f32 * ratio.clamp(0.05, 1.0)) as usize;
            simplify_qem(mesh, target_tris.max(4))
        } else {
            mesh.clone()
        }
    }
}
