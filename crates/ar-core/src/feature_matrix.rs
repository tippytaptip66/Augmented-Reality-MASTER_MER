use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FeatureStatus {
    ImplementedAndVerified,
    ImplementedButUnverified,
    Experimental,
    PartiallyImplemented,
    NotImplemented,
    BlockedByExternalRequirements,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FeatureParityEntry {
    pub id: u8,
    pub name: String,
    pub crate_owner: String,
    pub status: FeatureStatus,
    pub notes: String,
}

fn entry(
    id: u8,
    name: &str,
    crate_owner: &str,
    status: FeatureStatus,
    notes: &str,
) -> FeatureParityEntry {
    FeatureParityEntry {
        id,
        name: name.to_string(),
        crate_owner: crate_owner.to_string(),
        status,
        notes: notes.to_string(),
    }
}

pub fn default_feature_matrix() -> Vec<FeatureParityEntry> {
    vec![
        entry(
            1,
            "User registration & authentication",
            "ar-auth",
            FeatureStatus::ImplementedAndVerified,
            "Argon2id + JWT + rotating refresh + CSRF + API keys",
        ),
        entry(
            2,
            "User dashboard",
            "ar-web",
            FeatureStatus::ImplementedButUnverified,
            "Leptos WASM compiles on wasm32; live browser DOM untested",
        ),
        entry(
            3,
            "Project management",
            "ar-database",
            FeatureStatus::ImplementedAndVerified,
            "Projects & versions CRUD + ACLs verified in E2E",
        ),
        entry(
            4,
            "3D model upload",
            "ar-storage",
            FeatureStatus::ImplementedAndVerified,
            "Multipart/resumable + magic bytes + SHA-256 dedup",
        ),
        entry(
            5,
            "Single-image-to-3D generation",
            "ar-image-to-3d",
            FeatureStatus::Experimental,
            "Depth-SDF + Surface Nets baseline; ONNX optional without weights",
        ),
        entry(
            6,
            "Multi-image photogrammetry",
            "ar-sfm/ar-mvs",
            FeatureStatus::PartiallyImplemented,
            "SfM, dense MVS, texture & keyframe tests pass; optional COLMAP",
        ),
        entry(
            7,
            "Video-to-3D reconstruction",
            "ar-reconstruction",
            FeatureStatus::PartiallyImplemented,
            "Keyframe scorer tested; optional ffmpeg CLI for video decode",
        ),
        entry(
            8,
            "3D Gaussian Splatting",
            "ar-gaussian-splat",
            FeatureStatus::Experimental,
            "CPU Adam training + PLY/SPZ verified + WGSL renderer",
        ),
        entry(
            9,
            "AR text creation",
            "ar-mesh",
            FeatureStatus::ImplementedAndVerified,
            "TTF outline triangulation + extrusion -> GLB/USDZ",
        ),
        entry(
            10,
            "AR logo creation",
            "ar-mesh",
            FeatureStatus::ImplementedAndVerified,
            "SVG/raster contour extrusion unit-tested",
        ),
        entry(
            11,
            "AR photo creation",
            "ar-mesh/ar-texture",
            FeatureStatus::ImplementedAndVerified,
            "Textured frame + relief option -> GLB/USDZ",
        ),
        entry(
            12,
            "AR video playback",
            "ar-renderer/ar-webxr",
            FeatureStatus::PartiallyImplemented,
            "Video asset upload & route ready; live browser playback untested",
        ),
        entry(
            13,
            "AR portal creation",
            "ar-mesh/ar-renderer",
            FeatureStatus::ImplementedAndVerified,
            "360 equirectangular sphere + doorway mask -> GLB/USDZ",
        ),
        entry(
            14,
            "AR face filters",
            "ar-tracking",
            FeatureStatus::Experimental,
            "Kabsch 3D landmark pose fit tested; client detector weights external",
        ),
        entry(
            15,
            "Interactive AR experiences",
            "ar-core/ar-web",
            FeatureStatus::ImplementedAndVerified,
            "Hotspots, metadata & live AR Data API verified in E2E",
        ),
        entry(
            16,
            "Dynamic QR code generation",
            "ar-qrcode",
            FeatureStatus::ImplementedAndVerified,
            "EC-H SVG/PNG + rqrr decode check + mutable /ar/{id}",
        ),
        entry(
            17,
            "AR experience editor",
            "ar-web",
            FeatureStatus::PartiallyImplemented,
            "PATCH API verified; WASM 3D preview untested in browser",
        ),
        entry(
            18,
            "3D model optimization",
            "ar-mesh",
            FeatureStatus::ImplementedAndVerified,
            "QEM decimation + meshopt cache optimization tested",
        ),
        entry(
            19,
            "3D model conversion",
            "ar-export",
            FeatureStatus::ImplementedAndVerified,
            "GLB/glTF/OBJ/STL/PLY/pure-Rust USDZ roundtrip verified",
        ),
        entry(
            20,
            "Spatial object placement",
            "ar-webxr/ar-slam",
            FeatureStatus::PartiallyImplemented,
            "WebXR/Quick Look/Scene Viewer, plane RANSAC, Rapier & SLAM init tested; monocular scale",
        ),
        entry(
            21,
            "Analytics dashboard",
            "ar-analytics",
            FeatureStatus::ImplementedAndVerified,
            "Salted HMAC IP hashing, UA classification & CSV/JSON export",
        ),
        entry(
            22,
            "API access",
            "ar-api",
            FeatureStatus::ImplementedAndVerified,
            "OpenAPI 3.1 + offline /docs + API keys + AR Data API",
        ),
        entry(
            23,
            "Administrative dashboard",
            "ar-api/ar-web",
            FeatureStatus::ImplementedAndVerified,
            "RBAC admin routes + audit logs + live feature matrix",
        ),
        entry(
            24,
            "Project sharing",
            "ar-database",
            FeatureStatus::ImplementedAndVerified,
            "Teams, collaborator share & public/password visibility",
        ),
        entry(
            25,
            "Model export & download",
            "ar-export/ar-storage",
            FeatureStatus::ImplementedAndVerified,
            "HMAC signed URL downloads & asset serving verified",
        ),
        entry(
            26,
            "AI-assisted image analysis",
            "ar-inference",
            FeatureStatus::Experimental,
            "CV metrics + optional ONNX analysis endpoint without bundled LLM",
        ),
    ]
}
