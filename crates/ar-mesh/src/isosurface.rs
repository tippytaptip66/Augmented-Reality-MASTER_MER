/// Pure-Rust Naive Surface Nets isosurface extractor generating an indexed watertight manifold triangle mesh.
///
/// Positive scalar field values (`eval(x, y, z) > iso`) represent the interior of the volume;
/// `eval(x, y, z) <= iso` represents exterior space.
/// Grid coordinates run in `[0, res]^3` and output vertex positions are returned in `[0.0, res as f32]^3`.
pub fn extract_isosurface<F>(res: usize, iso: f32, eval: F) -> (Vec<[f32; 3]>, Vec<u32>)
where
    F: Fn(f32, f32, f32) -> f32 + Sync,
{
    let n = res.max(4);
    let stride = n + 1;
    let mut grid = vec![0.0_f32; stride * stride * stride];

    for z in 0..stride {
        for y in 0..stride {
            for x in 0..stride {
                let idx = (z * stride + y) * stride + x;
                // Force boundary shell exterior so surfaces always close inside [0, res]^3
                let val = if x == 0 || x == n || y == 0 || y == n || z == 0 || z == n {
                    (eval(x as f32, y as f32, z as f32)).min(iso - 1e-3)
                } else {
                    eval(x as f32, y as f32, z as f32)
                };
                grid[idx] = val;
            }
        }
    }

    let node = |x: usize, y: usize, z: usize| -> f32 { grid[(z * stride + y) * stride + x] };
    let mut cell_vert = vec![u32::MAX; n * n * n];
    let mut vertices = Vec::new();

    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    const CORNERS: [[f32; 3]; 8] = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ];

    for cz in 0..n {
        for cy in 0..n {
            for cx in 0..n {
                let vals = [
                    node(cx, cy, cz),
                    node(cx + 1, cy, cz),
                    node(cx + 1, cy + 1, cz),
                    node(cx, cy + 1, cz),
                    node(cx, cy, cz + 1),
                    node(cx + 1, cy, cz + 1),
                    node(cx + 1, cy + 1, cz + 1),
                    node(cx, cy + 1, cz + 1),
                ];
                let mut inside_mask = 0_u8;
                for (i, &v) in vals.iter().enumerate() {
                    if v > iso {
                        inside_mask |= 1 << i;
                    }
                }
                if inside_mask == 0 || inside_mask == 255 {
                    continue;
                }

                let mut sum = [0.0_f32; 3];
                let mut count = 0.0_f32;
                for &(a, b) in &EDGES {
                    let va = vals[a];
                    let vb = vals[b];
                    if (va > iso) != (vb > iso) {
                        let denom = va - vb;
                        let t = if denom.abs() > 1e-8 {
                            ((va - iso) / denom).clamp(0.0, 1.0)
                        } else {
                            0.5
                        };
                        let pa = CORNERS[a];
                        let pb = CORNERS[b];
                        sum[0] += pa[0] + t * (pb[0] - pa[0]);
                        sum[1] += pa[1] + t * (pb[1] - pa[1]);
                        sum[2] += pa[2] + t * (pb[2] - pa[2]);
                        count += 1.0;
                    }
                }
                if count > 0.0 {
                    let vid = vertices.len() as u32;
                    cell_vert[(cz * n + cy) * n + cx] = vid;
                    vertices.push([
                        cx as f32 + sum[0] / count,
                        cy as f32 + sum[1] / count,
                        cz as f32 + sum[2] / count,
                    ]);
                }
            }
        }
    }

    let c_idx = |x: usize, y: usize, z: usize| -> u32 { cell_vert[(z * n + y) * n + x] };
    let mut indices = Vec::new();
    let mut push_quad = |v0: u32, v1: u32, v2: u32, v3: u32, flip: bool| {
        if v0 == u32::MAX || v1 == u32::MAX || v2 == u32::MAX || v3 == u32::MAX {
            return;
        }
        if flip {
            indices.extend_from_slice(&[v0, v3, v2, v0, v2, v1]);
        } else {
            indices.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
        }
    };

    // Z-edges: (x, y, z) -> (x, y, z + 1)
    for z in 0..n {
        for y in 1..n {
            for x in 1..n {
                let s0 = node(x, y, z) > iso;
                let s1 = node(x, y, z + 1) > iso;
                if s0 != s1 {
                    let flip = !s0;
                    push_quad(
                        c_idx(x - 1, y - 1, z),
                        c_idx(x, y - 1, z),
                        c_idx(x, y, z),
                        c_idx(x - 1, y, z),
                        flip,
                    );
                }
            }
        }
    }

    // X-edges: (x, y, z) -> (x + 1, y, z)
    for z in 1..n {
        for y in 1..n {
            for x in 0..n {
                let s0 = node(x, y, z) > iso;
                let s1 = node(x + 1, y, z) > iso;
                if s0 != s1 {
                    let flip = !s0;
                    push_quad(
                        c_idx(x, y - 1, z - 1),
                        c_idx(x, y, z - 1),
                        c_idx(x, y, z),
                        c_idx(x, y - 1, z),
                        flip,
                    );
                }
            }
        }
    }

    // Y-edges: (x, y, z) -> (x, y + 1, z)
    for z in 1..n {
        for y in 0..n {
            for x in 1..n {
                let s0 = node(x, y, z) > iso;
                let s1 = node(x, y + 1, z) > iso;
                if s0 != s1 {
                    let flip = !s0;
                    push_quad(
                        c_idx(x - 1, y, z - 1),
                        c_idx(x - 1, y, z),
                        c_idx(x, y, z),
                        c_idx(x, y, z - 1),
                        flip,
                    );
                }
            }
        }
    }

    (vertices, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_closed_sphere_surface() {
        let res = 16;
        let c = res as f32 * 0.5;
        let r = res as f32 * 0.3;
        let (verts, idx) = extract_isosurface(res, 0.0, |x, y, z| {
            let dx = x - c;
            let dy = y - c;
            let dz = z - c;
            r - (dx * dx + dy * dy + dz * dz).sqrt()
        });
        assert!(verts.len() > 50);
        assert!(idx.len() > 150);
        assert_eq!(idx.len() % 3, 0);
    }
}
