use ar_core::{ArError, ArResult};
use ar_mesh::MeshData;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Glb,
    Gltf,
    Obj,
    Stl,
    Ply,
    Usdz,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportReport {
    pub format: ExportFormat,
    pub bytes_len: usize,
    pub warnings: Vec<String>,
}

pub fn export_mesh(mesh: &MeshData, format: ExportFormat) -> ArResult<(Vec<u8>, ExportReport)> {
    let mut warnings = mesh.warnings.clone();
    let bytes = match format {
        ExportFormat::Glb => export_glb(mesh)?,
        ExportFormat::Gltf => export_gltf_embedded(mesh)?,
        ExportFormat::Obj => {
            if mesh.material.albedo_png.is_some() {
                warnings.push(
                    "OBJ export emits geometry/UVs; external MTL texture requires paired asset"
                        .to_string(),
                );
            }
            export_obj(mesh)
        }
        ExportFormat::Stl => {
            if mesh.material.albedo_png.is_some() {
                warnings.push(
                    "STL format does not support materials, UVs, or vertex colors".to_string(),
                );
            }
            export_stl_binary(mesh)
        }
        ExportFormat::Ply => export_ply_ascii(mesh),
        ExportFormat::Usdz => export_usdz(mesh, &mut warnings)?,
    };
    let len = bytes.len();
    Ok((
        bytes,
        ExportReport {
            format,
            bytes_len: len,
            warnings,
        },
    ))
}

/// Build a valid glTF 2.0 binary `.glb` container with positions, normals, UVs, vertex colors, indices, and optional PNG PBR texture.
pub fn export_glb(mesh: &MeshData) -> ArResult<Vec<u8>> {
    let (json_bytes, bin_bytes) = build_gltf_payload(mesh, false)?;
    let mut json_padded = json_bytes;
    while json_padded.len() % 4 != 0 {
        json_padded.push(b' ');
    }
    let mut bin_padded = bin_bytes;
    while bin_padded.len() % 4 != 0 {
        bin_padded.push(0);
    }

    let total_len = 12 + 8 + json_padded.len() + 8 + bin_padded.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());

    out.extend_from_slice(&(json_padded.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes()); // JSON
    out.extend_from_slice(&json_padded);

    out.extend_from_slice(&(bin_padded.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942_u32.to_le_bytes()); // BIN
    out.extend_from_slice(&bin_padded);

    Ok(out)
}

pub fn export_gltf_embedded(mesh: &MeshData) -> ArResult<Vec<u8>> {
    let (json_bytes, _) = build_gltf_payload(mesh, true)?;
    Ok(json_bytes)
}

fn build_gltf_payload(mesh: &MeshData, embed_base64_uri: bool) -> ArResult<(Vec<u8>, Vec<u8>)> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Err(ArError::Validation(
            "cannot export empty mesh to glTF/GLB".to_string(),
        ));
    }
    let bb = mesh.bounds();
    let mut bin = Vec::new();

    let pos_offset = 0_usize;
    for v in &mesh.vertices {
        for f in v.position {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_offset;

    let norm_offset = bin.len();
    for v in &mesh.vertices {
        for f in v.normal {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let norm_len = bin.len() - norm_offset;

    let uv_offset = bin.len();
    for v in &mesh.vertices {
        for f in v.uv {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let uv_len = bin.len() - uv_offset;

    let col_offset = bin.len();
    for v in &mesh.vertices {
        for f in v.color {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let col_len = bin.len() - col_offset;

    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let idx_offset = bin.len();
    for &idx in &mesh.indices {
        bin.extend_from_slice(&idx.to_le_bytes());
    }
    let idx_len = bin.len() - idx_offset;

    let mut buffer_views = vec![
        serde_json::json!({"buffer": 0, "byteOffset": pos_offset, "byteLength": pos_len, "target": 34962}),
        serde_json::json!({"buffer": 0, "byteOffset": norm_offset, "byteLength": norm_len, "target": 34962}),
        serde_json::json!({"buffer": 0, "byteOffset": uv_offset, "byteLength": uv_len, "target": 34962}),
        serde_json::json!({"buffer": 0, "byteOffset": col_offset, "byteLength": col_len, "target": 34962}),
        serde_json::json!({"buffer": 0, "byteOffset": idx_offset, "byteLength": idx_len, "target": 34963}),
    ];

    let mut images = Vec::new();
    let mut textures = Vec::new();
    let mut samplers = Vec::new();

    let mut pbr = serde_json::json!({
        "baseColorFactor": mesh.material.base_color,
        "metallicFactor": mesh.material.metallic,
        "roughnessFactor": mesh.material.roughness
    });

    if let Some(png) = &mesh.material.albedo_png {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let tex_offset = bin.len();
        bin.extend_from_slice(png);
        let tex_len = png.len();
        let bv_idx = buffer_views.len();
        buffer_views.push(
            serde_json::json!({"buffer": 0, "byteOffset": tex_offset, "byteLength": tex_len}),
        );
        images.push(serde_json::json!({"bufferView": bv_idx, "mimeType": "image/png"}));
        samplers.push(serde_json::json!({"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497}));
        textures.push(serde_json::json!({"sampler": 0, "source": 0}));
        pbr["baseColorTexture"] = serde_json::json!({"index": 0});
    }

    let vcount = mesh.vertices.len();
    let icount = mesh.indices.len();

    let buffer_obj = if embed_base64_uri {
        use std::fmt::Write;
        const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut uri = String::from("data:application/octet-stream;base64,");
        for chunk in bin.chunks(3) {
            let b0 = chunk[0] as usize;
            let b1 = *chunk.get(1).unwrap_or(&0) as usize;
            let b2 = *chunk.get(2).unwrap_or(&0) as usize;
            let n = (b0 << 16) | (b1 << 8) | b2;
            let _ = uri.write_char(B64[(n >> 18) & 63] as char);
            let _ = uri.write_char(B64[(n >> 12) & 63] as char);
            let _ = uri.write_char(if chunk.len() > 1 {
                B64[(n >> 6) & 63] as char
            } else {
                '='
            });
            let _ = uri.write_char(if chunk.len() > 2 {
                B64[n & 63] as char
            } else {
                '='
            });
        }
        serde_json::json!([{"byteLength": bin.len(), "uri": uri}])
    } else {
        serde_json::json!([{"byteLength": bin.len()}])
    };

    let mut root = serde_json::json!({
        "asset": { "version": "2.0", "generator": "ar-platform-rust" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": mesh.name }],
        "meshes": [{
            "name": mesh.name,
            "primitives": [{
                "attributes": {
                    "POSITION": 0,
                    "NORMAL": 1,
                    "TEXCOORD_0": 2,
                    "COLOR_0": 3
                },
                "indices": 4,
                "material": 0
            }]
        }],
        "materials": [{
            "name": mesh.material.name,
            "doubleSided": mesh.material.double_sided,
            "pbrMetallicRoughness": pbr
        }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": vcount, "type": "VEC3", "min": bb.min, "max": bb.max },
            { "bufferView": 1, "componentType": 5126, "count": vcount, "type": "VEC3" },
            { "bufferView": 2, "componentType": 5126, "count": vcount, "type": "VEC2" },
            { "bufferView": 3, "componentType": 5126, "count": vcount, "type": "VEC4" },
            { "bufferView": 4, "componentType": 5125, "count": icount, "type": "SCALAR" }
        ],
        "bufferViews": buffer_views,
        "buffers": buffer_obj
    });
    if !images.is_empty() {
        root["images"] = serde_json::Value::Array(images);
        root["textures"] = serde_json::Value::Array(textures);
        root["samplers"] = serde_json::Value::Array(samplers);
    }

    let json = serde_json::to_vec(&root).map_err(|e| ArError::Processing(e.to_string()))?;
    Ok((json, bin))
}

pub fn export_obj(mesh: &MeshData) -> Vec<u8> {
    let mut s = format!("# ar-platform OBJ\no {}\n", mesh.name);
    for v in &mesh.vertices {
        s.push_str(&format!(
            "v {} {} {}\n",
            v.position[0], v.position[1], v.position[2]
        ));
    }
    for v in &mesh.vertices {
        s.push_str(&format!("vt {} {}\n", v.uv[0], 1.0 - v.uv[1]));
    }
    for v in &mesh.vertices {
        s.push_str(&format!(
            "vn {} {} {}\n",
            v.normal[0], v.normal[1], v.normal[2]
        ));
    }
    for tri in mesh.indices.chunks_exact(3) {
        let (a, b, c) = (tri[0] + 1, tri[1] + 1, tri[2] + 1);
        s.push_str(&format!("f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}\n"));
    }
    s.into_bytes()
}

pub fn export_stl_binary(mesh: &MeshData) -> Vec<u8> {
    let tri_count = (mesh.indices.len() / 3) as u32;
    let mut out = Vec::with_capacity(84 + tri_count as usize * 50);
    let mut header = [0_u8; 80];
    let title = b"ar-platform binary STL";
    header[..title.len()].copy_from_slice(title);
    out.extend_from_slice(&header);
    out.extend_from_slice(&tri_count.to_le_bytes());

    for tri in mesh.indices.chunks_exact(3) {
        let p0 = glam::Vec3::from(mesh.vertices[tri[0] as usize].position);
        let p1 = glam::Vec3::from(mesh.vertices[tri[1] as usize].position);
        let p2 = glam::Vec3::from(mesh.vertices[tri[2] as usize].position);
        let n = (p1 - p0).cross(p2 - p0).normalize_or(glam::Vec3::Y);
        for f in n.to_array() {
            out.extend_from_slice(&f.to_le_bytes());
        }
        for p in [p0, p1, p2] {
            for f in p.to_array() {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out.extend_from_slice(&0_u16.to_le_bytes());
    }
    out
}

pub fn export_ply_ascii(mesh: &MeshData) -> Vec<u8> {
    let tri_count = mesh.indices.len() / 3;
    let mut s = format!(
        "ply\nformat ascii 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face {}\nproperty list uchar int vertex_indices\nend_header\n",
        mesh.vertices.len(),
        tri_count
    );
    for v in &mesh.vertices {
        let r = (v.color[0].clamp(0.0, 1.0) * 255.0) as u8;
        let g = (v.color[1].clamp(0.0, 1.0) * 255.0) as u8;
        let b = (v.color[2].clamp(0.0, 1.0) * 255.0) as u8;
        s.push_str(&format!(
            "{} {} {} {} {} {} {} {} {}\n",
            v.position[0],
            v.position[1],
            v.position[2],
            v.normal[0],
            v.normal[1],
            v.normal[2],
            r,
            g,
            b
        ));
    }
    for tri in mesh.indices.chunks_exact(3) {
        s.push_str(&format!("3 {} {} {}\n", tri[0], tri[1], tri[2]));
    }
    s.into_bytes()
}

/// Package a valid Apple AR Quick Look `.usdz` archive containing USDA scene + optional texture (uncompressed Store ZIP).
pub fn export_usdz(mesh: &MeshData, warnings: &mut Vec<String>) -> ArResult<Vec<u8>> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Err(ArError::Validation(
            "cannot export empty mesh to USDZ".to_string(),
        ));
    }

    let mut points_str = String::new();
    let mut normals_str = String::new();
    let mut uvs_str = String::new();
    for (i, v) in mesh.vertices.iter().enumerate() {
        if i > 0 {
            points_str.push_str(", ");
            normals_str.push_str(", ");
            uvs_str.push_str(", ");
        }
        points_str.push_str(&format!(
            "({}, {}, {})",
            v.position[0], v.position[1], v.position[2]
        ));
        normals_str.push_str(&format!(
            "({}, {}, {})",
            v.normal[0], v.normal[1], v.normal[2]
        ));
        uvs_str.push_str(&format!("({}, {})", v.uv[0], 1.0 - v.uv[1]));
    }

    let tri_count = mesh.indices.len() / 3;
    let counts_str = vec!["3"; tri_count].join(", ");
    let indices_str = mesh
        .indices
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");

    let has_tex = mesh.material.albedo_png.is_some();
    let bc = mesh.material.base_color;
    let shader_block = if has_tex {
        format!(
            r#"
        def Shader "PreviewSurface"
        {{
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Scene/Material/AlbedoTex.outputs:rgb>
            float inputs:metallic = {}
            float inputs:roughness = {}
            token outputs:surface
        }}
        def Shader "AlbedoTex"
        {{
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @albedo.png@
            float2 inputs:st.connect = </Scene/Material/PrimvarReader.outputs:result>
            float3 outputs:rgb
        }}
        def Shader "PrimvarReader"
        {{
            uniform token info:id = "UsdPrimvarReader_float2"
            token inputs:varname = "st"
            float2 outputs:result
        }}"#,
            mesh.material.metallic, mesh.material.roughness
        )
    } else {
        format!(
            r#"
        def Shader "PreviewSurface"
        {{
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor = ({}, {}, {})
            float inputs:metallic = {}
            float inputs:roughness = {}
            token outputs:surface
        }}"#,
            bc[0], bc[1], bc[2], mesh.material.metallic, mesh.material.roughness
        )
    };

    let usda = format!(
        r#"#usda 1.0
(
    defaultPrim = "Scene"
    metersPerUnit = 1
    upAxis = "Y"
)

def Xform "Scene"
{{
    def Mesh "Object" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    )
    {{
        rel material:binding = </Scene/Material>
        int[] faceVertexCounts = [{counts_str}]
        int[] faceVertexIndices = [{indices_str}]
        point3f[] points = [{points_str}]
        normal3f[] normals = [{normals_str}]
        texCoord2f[] primvars:st = [{uvs_str}] (
            interpolation = "vertex"
        )
        uniform token subdivisionScheme = "none"
    }}

    def Material "Material"
    {{
        token outputs:surface.connect = </Scene/Material/PreviewSurface.outputs:surface>
{shader_block}
    }}
}}
"#
    );

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        // USDZ requires Stored (uncompressed) entries, ideally 64-byte aligned via default options
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("scene.usda", opts)
            .map_err(|e| ArError::Processing(e.to_string()))?;
        zip.write_all(usda.as_bytes())
            .map_err(|e| ArError::Processing(e.to_string()))?;
        if let Some(png) = &mesh.material.albedo_png {
            zip.start_file("albedo.png", opts)
                .map_err(|e| ArError::Processing(e.to_string()))?;
            zip.write_all(png)
                .map_err(|e| ArError::Processing(e.to_string()))?;
        }
        zip.finish()
            .map_err(|e| ArError::Processing(e.to_string()))?;
    }
    warnings.push("USDZ generated via native USDA + Stored ZIP packager; optional external usdconvert adapter not required for baseline Quick Look".to_string());
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ar_mesh::{generate_text_mesh, load_mesh_bytes};

    #[test]
    fn roundtrip_glb_obj_stl_ply_and_usdz() {
        let mesh = generate_text_mesh("AR", None, 0.2, 0.01, [0.2, 0.7, 0.9, 1.0]).unwrap();
        let (glb, _) = export_mesh(&mesh, ExportFormat::Glb).unwrap();
        assert_eq!(&glb[0..4], b"glTF");
        let parsed = load_mesh_bytes("out.glb", &glb).unwrap();
        assert_eq!(parsed.indices.len(), mesh.indices.len());

        let (obj, _) = export_mesh(&mesh, ExportFormat::Obj).unwrap();
        assert!(load_mesh_bytes("out.obj", &obj).is_ok());

        let (stl, _) = export_mesh(&mesh, ExportFormat::Stl).unwrap();
        assert!(load_mesh_bytes("out.stl", &stl).is_ok());

        let (ply, _) = export_mesh(&mesh, ExportFormat::Ply).unwrap();
        assert!(load_mesh_bytes("out.ply", &ply).is_ok());

        let (usdz, rep) = export_mesh(&mesh, ExportFormat::Usdz).unwrap();
        assert_eq!(&usdz[0..4], b"PK\x03\x04");
        assert!(!rep.warnings.is_empty());
    }
}
