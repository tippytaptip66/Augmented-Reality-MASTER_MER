use ar_camera::CameraIntrinsics;
use ar_core::{ArError, ArResult, AssetRecord, GenerationJobRecord, PlatformConfig, sha256_hex};
use ar_database::Database;
use ar_export::{ExportFormat, export_mesh};
use ar_gaussian_splat::{GaussianSplatCloud, SplatTrainConfig};
use ar_image_to_3d::{ImageTo3dConfig, reconstruct_image_to_3d};
use ar_inference::ModelRegistry;
use ar_jobs::JobBroker;
use ar_mesh::{
    MeshData, MeshStats, MeshVertex, generate_logo_mesh_from_raster, generate_logo_mesh_from_svg,
    generate_photo_frame_mesh, generate_portal_mesh, generate_text_mesh, load_mesh_bytes,
    optimize_mesh_cache, simplify_qem,
};
use ar_reconstruction::{
    KeyframeConfig, extract_frames_with_ffmpeg, reconstruct_gaussian_splat_from_views,
    reconstruct_multiview_mesh, select_keyframes,
};
use ar_segmentation::analyze_image_content;
use ar_sfm::{InputView, SparsePoint};
use ar_storage::{StorageBackend, content_addressed_key};
use ar_vision::GrayImageF32;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshAssetOutputs {
    pub glb_asset_id: String,
    pub usdz_asset_id: String,
    pub model_id: String,
    pub stats: MeshStats,
}

/// Persist asset bytes into object storage with global storage deduplication and per-owner asset records.
pub async fn persist_asset_bytes(
    db: &Database,
    storage: &Arc<dyn StorageBackend>,
    owner_id: &str,
    project_id: Option<&str>,
    filename: &str,
    asset_kind: &str,
    mime_type: &str,
    data: Vec<u8>,
) -> ArResult<AssetRecord> {
    let sha = sha256_hex(&data);
    if let Some(existing) = db.find_asset_by_sha256_for_owner(owner_id, &sha).await? {
        return Ok(existing);
    }

    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("bin");
    let storage_key = match db.find_any_storage_key_by_sha256(&sha).await? {
        Some(existing_key) => {
            if !storage.exists(&existing_key).await.unwrap_or(false) {
                storage
                    .put_bytes(&existing_key, Bytes::from(data.clone()))
                    .await?;
            }
            existing_key
        }
        None => {
            let key = content_addressed_key(&sha, ext);
            storage.put_bytes(&key, Bytes::from(data.clone())).await?;
            key
        }
    };

    db.create_asset(
        owner_id,
        project_id,
        filename,
        asset_kind,
        mime_type,
        &sha,
        data.len() as i64,
        &storage_key,
    )
    .await
}

fn parse_hex_color_f32(hex: &str, default: [f32; 4]) -> [f32; 4] {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0];
    }
    default
}

async fn check_cancelled(db: &Database, broker: &JobBroker, job_id: &str) -> ArResult<()> {
    if broker.token_for(job_id).is_cancelled() {
        return Err(ArError::Conflict("job cancelled by user".to_string()));
    }
    let job = db.get_job_internal(job_id).await?;
    if job.cancel_requested || job.status == "canceling" || job.status == "canceled" {
        return Err(ArError::Conflict("job cancelled by user".to_string()));
    }
    Ok(())
}

async fn export_and_save_mesh_outputs(
    db: &Database,
    storage: &Arc<dyn StorageBackend>,
    job: &GenerationJobRecord,
    stem: &str,
    source_format: &str,
    mesh: &MeshData,
) -> ArResult<MeshAssetOutputs> {
    let stats = mesh.stats();
    let (glb_bytes, _) = export_mesh(mesh, ExportFormat::Glb)?;
    let (usdz_bytes, _) = export_mesh(mesh, ExportFormat::Usdz)?;

    let proj = job.project_id.as_deref();
    let glb_asset = persist_asset_bytes(
        db,
        storage,
        &job.owner_id,
        proj,
        &format!("{stem}.glb"),
        "model_3d",
        "model/gltf-binary",
        glb_bytes,
    )
    .await?;
    let usdz_asset = persist_asset_bytes(
        db,
        storage,
        &job.owner_id,
        proj,
        &format!("{stem}.usdz"),
        "model_3d",
        "model/vnd.usdz+zip",
        usdz_bytes,
    )
    .await?;

    let model_id = db
        .record_model_metadata(
            &job.owner_id,
            proj,
            stem,
            source_format,
            stats.vertex_count as i32,
            stats.triangle_count as i32,
            stats.bounds.min,
            stats.bounds.max,
            stats.has_uvs,
            Some(&glb_asset.id),
            Some(&usdz_asset.id),
            None,
        )
        .await?;

    if let Some(exp_id) = job.experience_id.as_deref() {
        let _ = db
            .update_experience_for_owner(
                exp_id,
                &job.owner_id,
                None,
                None,
                Some(&glb_asset.id),
                Some(&usdz_asset.id),
                None,
                None,
                None,
            )
            .await;
    }

    Ok(MeshAssetOutputs {
        glb_asset_id: glb_asset.id,
        usdz_asset_id: usdz_asset.id,
        model_id,
        stats,
    })
}

async fn load_user_asset_bytes(
    db: &Database,
    storage: &Arc<dyn StorageBackend>,
    asset_id: &str,
    owner_id: &str,
) -> ArResult<(AssetRecord, Bytes)> {
    let asset = db.get_asset_for_user(asset_id, owner_id, false).await?;
    let data = storage.get_bytes(&asset.storage_key).await?;
    Ok((asset, data))
}

fn ensure_asset_kind(
    asset: &AssetRecord,
    allowed_kinds: &[&str],
    expected_desc: &str,
) -> ArResult<()> {
    if allowed_kinds.iter().any(|k| *k == asset.asset_kind) {
        return Ok(());
    }
    Err(ArError::UnsupportedMediaType(format!(
        "asset '{}' ({}) has type '{}', expected {}",
        asset.filename, asset.id, asset.asset_kind, expected_desc
    )))
}

/// Build an anatomical face-filter visor/mask mesh anchored around nose-bridge/inter-pupillary origin.
fn generate_face_filter_mesh(
    name: &str,
    color: [f32; 4],
    image_overlay: Option<&[u8]>,
) -> ArResult<MeshData> {
    let mut mesh = if let Some(img_bytes) = image_overlay {
        generate_photo_frame_mesh(img_bytes, color, 0.02)?
    } else {
        // Construct sculpted twin-lens visor + bridge bar geometry scaled to average human inter-pupillary width (~0.14m normalized to 1.0)
        let mut visor = MeshData::new(name);
        let segs = 12_u32;
        for side in [-0.28_f32, 0.28_f32] {
            let center = visor.vertices.len() as u32;
            visor.vertices.push(MeshVertex {
                position: [side, 0.05, 0.06],
                normal: [0.0, 0.0, 1.0],
                uv: [0.5, 0.5],
                color,
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
            for i in 0..=segs {
                let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                let rx = a.cos() * 0.22;
                let ry = a.sin() * 0.14;
                visor.vertices.push(MeshVertex {
                    position: [side + rx, 0.05 + ry, 0.04],
                    normal: [rx, ry, 0.5],
                    uv: [0.5 + a.cos() * 0.5, 0.5 + a.sin() * 0.5],
                    color,
                    tangent: [1.0, 0.0, 0.0, 1.0],
                });
            }
            for i in 0..segs {
                visor
                    .indices
                    .extend_from_slice(&[center, center + 1 + i, center + 2 + i]);
            }
        }
        // Nose bridge strut
        let b = visor.vertices.len() as u32;
        let pts = [
            [-0.10, 0.04, 0.06],
            [0.10, 0.04, 0.06],
            [0.10, 0.09, 0.06],
            [-0.10, 0.09, 0.06],
        ];
        for p in pts {
            visor.vertices.push(MeshVertex {
                position: p,
                normal: [0.0, 0.0, 1.0],
                uv: [0.5, 0.5],
                color,
                tangent: [1.0, 0.0, 0.0, 1.0],
            });
        }
        visor
            .indices
            .extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        visor
    };
    mesh.name = name.to_string();
    mesh.compute_normals();
    mesh.compute_tangents();
    Ok(mesh)
}

/// Execute a claimed generation job cleanly across all supported pipelines.
pub async fn execute_job(
    db: &Database,
    storage: &Arc<dyn StorageBackend>,
    broker: &JobBroker,
    cfg: &PlatformConfig,
    registry: &Arc<ModelRegistry>,
    job: &GenerationJobRecord,
) -> ArResult<serde_json::Value> {
    check_cancelled(db, broker, &job.id).await?;
    let input = &job.input_payload_json;
    let payload_str = |k: &str| input.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
    let payload_f32 = |k: &str, d: f32| {
        input
            .get(k)
            .and_then(|v| v.as_f64())
            .map(|n| n as f32)
            .unwrap_or(d)
    };

    match job.job_type.as_str() {
        "text" | "ar_text" => {
            broker
                .report_progress(
                    &job.id,
                    15,
                    "Extruding 3D typography mesh",
                    serde_json::json!({}),
                )
                .await?;
            let text =
                payload_str("text").ok_or_else(|| ArError::Validation("missing 'text'".into()))?;
            let depth = payload_f32("depth", 0.18);
            let bevel = payload_f32("bevel", 0.015);
            let color = payload_str("color_hex")
                .map(|h| parse_hex_color_f32(&h, [0.18, 0.48, 0.96, 1.0]))
                .unwrap_or([0.18, 0.48, 0.96, 1.0]);
            let font_bytes = if let Some(fid) = payload_str("font_asset_id") {
                Some(
                    load_user_asset_bytes(db, storage, &fid, &job.owner_id)
                        .await?
                        .1
                        .to_vec(),
                )
            } else {
                None
            };
            let mesh = tokio::task::spawn_blocking(move || {
                let raw = generate_text_mesh(&text, font_bytes.as_deref(), depth, bevel, color)?;
                Ok::<MeshData, ArError>(optimize_mesh_cache(&raw, None))
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            check_cancelled(db, broker, &job.id).await?;
            broker
                .report_progress(
                    &job.id,
                    75,
                    "Exporting GLB and USDZ assets",
                    serde_json::json!({}),
                )
                .await?;
            let saved =
                export_and_save_mesh_outputs(db, storage, job, "ar_text", "generated_text", &mesh)
                    .await?;
            Ok(serde_json::to_value(saved).unwrap())
        }
        "logo" | "ar_logo" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(
                &asset,
                &["image", "vector"],
                "an SVG or image (PNG/JPEG/WebP)",
            )?;
            broker
                .report_progress(
                    &job.id,
                    20,
                    "Vectorizing & extruding 3D logo",
                    serde_json::json!({}),
                )
                .await?;
            let depth = payload_f32("depth", 0.14);
            let bevel = payload_f32("bevel", 0.012);
            let override_color =
                payload_str("color_hex").map(|h| parse_hex_color_f32(&h, [0.22, 0.52, 0.96, 1.0]));
            let is_svg =
                asset.filename.to_lowercase().ends_with(".svg") || asset.mime_type.contains("svg");

            let mesh = tokio::task::spawn_blocking(move || {
                if is_svg {
                    generate_logo_mesh_from_svg(&bytes, depth, bevel, override_color)
                } else {
                    generate_logo_mesh_from_raster(&bytes, depth)
                }
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            check_cancelled(db, broker, &job.id).await?;
            broker
                .report_progress(
                    &job.id,
                    75,
                    "Exporting GLB and USDZ assets",
                    serde_json::json!({}),
                )
                .await?;
            let saved =
                export_and_save_mesh_outputs(db, storage, job, "ar_logo", "generated_logo", &mesh)
                    .await?;
            Ok(serde_json::to_value(saved).unwrap())
        }
        "photo" | "ar_photo" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(&asset, &["image"], "an image (PNG/JPEG/WebP)")?;
            broker
                .report_progress(
                    &job.id,
                    25,
                    "Building framed AR photo relief mesh",
                    serde_json::json!({}),
                )
                .await?;
            let frame_color = payload_str("frame_color_hex")
                .map(|h| parse_hex_color_f32(&h, [0.12, 0.14, 0.18, 1.0]))
                .unwrap_or([0.12, 0.14, 0.18, 1.0]);
            let relief = payload_f32("relief_depth", 0.0);
            let mesh = tokio::task::spawn_blocking(move || {
                generate_photo_frame_mesh(&bytes, frame_color, relief)
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;
            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "ar_photo",
                "generated_photo",
                &mesh,
            )
            .await?;
            Ok(serde_json::to_value(saved).unwrap())
        }
        "portal" | "ar_portal" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(
                &asset,
                &["image"],
                "an equirectangular image (PNG/JPEG/WebP)",
            )?;
            broker
                .report_progress(
                    &job.id,
                    25,
                    "Generating 360-degree equirectangular AR portal",
                    serde_json::json!({}),
                )
                .await?;
            let radius = payload_f32("sphere_radius", 4.5);
            let door_w = payload_f32("door_width", 1.1);
            let door_h = payload_f32("door_height", 2.1);
            let mesh = tokio::task::spawn_blocking(move || {
                generate_portal_mesh(&bytes, radius, door_w, door_h)
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;
            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "ar_portal",
                "generated_portal",
                &mesh,
            )
            .await?;
            Ok(serde_json::to_value(saved).unwrap())
        }
        "face_filter" | "ar_face_filter" => {
            broker
                .report_progress(
                    &job.id,
                    25,
                    "Generating head-anchored face filter overlay",
                    serde_json::json!({}),
                )
                .await?;
            let color = payload_str("color_hex")
                .map(|h| parse_hex_color_f32(&h, [0.95, 0.25, 0.45, 1.0]))
                .unwrap_or([0.95, 0.25, 0.45, 1.0]);
            let overlay = if let Some(aid) = payload_str("asset_id") {
                Some(
                    load_user_asset_bytes(db, storage, &aid, &job.owner_id)
                        .await?
                        .1
                        .to_vec(),
                )
            } else {
                None
            };
            let mesh = tokio::task::spawn_blocking(move || {
                generate_face_filter_mesh("ar_face_filter", color, overlay.as_deref())
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;
            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "ar_face_filter",
                "face_filter",
                &mesh,
            )
            .await?;
            Ok(serde_json::json!({
                "outputs": saved,
                "anchor_mode": "nose_bridge_eye_interpupil",
                "requires_client_landmark_runtime": true
            }))
        }
        "image_to_3d" | "ai_3d" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(&asset, &["image"], "an image (PNG/JPEG/WebP)")?;
            broker
                .report_progress(
                    &job.id,
                    20,
                    "Running foreground segmentation & depth estimation",
                    serde_json::json!({}),
                )
                .await?;
            let vox_res = input
                .get("voxel_resolution")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(48);
            let target_tris = input
                .get("target_triangles")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(8_000);
            let thickness = payload_f32("thickness_scale", 0.35);

            let out = reconstruct_image_to_3d(
                registry,
                cfg.ort_lib_path.as_deref(),
                &bytes,
                &ImageTo3dConfig {
                    voxel_resolution: vox_res,
                    target_triangles: target_tris,
                    thickness_scale: thickness,
                },
            )
            .await?;

            check_cancelled(db, broker, &job.id).await?;
            broker
                .report_progress(
                    &job.id,
                    80,
                    "Saving reconstructed GLB & USDZ assets",
                    serde_json::json!({}),
                )
                .await?;
            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "image_to_3d",
                "image_to_3d",
                &out.mesh,
            )
            .await?;
            Ok(serde_json::json!({
                "outputs": saved,
                "runtime_mode": out.runtime_mode,
                "limitations_notice": out.limitations_notice
            }))
        }
        "photogrammetry" | "object_capture" => {
            let asset_ids: Vec<String> = input
                .get("asset_ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if asset_ids.len() < 2 {
                return Err(ArError::Validation(
                    "photogrammetry requires at least 2 multi-view images".to_string(),
                ));
            }
            let session_id = db
                .create_reconstruction_session(&job.id, &job.owner_id, "photogrammetry")
                .await?;
            broker
                .report_progress(
                    &job.id,
                    15,
                    "Decoding multi-view camera frames",
                    serde_json::json!({}),
                )
                .await?;
            let mut views = Vec::with_capacity(asset_ids.len());
            for (idx, aid) in asset_ids.iter().enumerate() {
                check_cancelled(db, broker, &job.id).await?;
                let (asset, bytes) = load_user_asset_bytes(db, storage, aid, &job.owner_id).await?;
                ensure_asset_kind(&asset, &["image"], "an image (PNG/JPEG/WebP)")?;
                let dyn_img = image::load_from_memory(&bytes).map_err(|e| {
                    ArError::UnsupportedMediaType(format!("image decode failed: {e}"))
                })?;
                let resized = if dyn_img.width() > 640 {
                    dyn_img.resize(640, 480, image::imageops::FilterType::Triangle)
                } else {
                    dyn_img
                };
                let gray = GrayImageF32::from_dynamic(&resized);
                let intrinsics = CameraIntrinsics::from_fov(gray.width, gray.height, 60.0);
                views.push(InputView {
                    id: idx,
                    image: resized,
                    gray,
                    intrinsics,
                });
            }
            broker
                .report_progress(
                    &job.id,
                    40,
                    "Running SfM bundle adjustment & dense MVS meshing",
                    serde_json::json!({}),
                )
                .await?;
            let colmap_bin = cfg.colmap_bin.clone();
            let mv_out = tokio::task::spawn_blocking(move || {
                reconstruct_multiview_mesh(&views, true, &colmap_bin)
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            let _ = db
                .update_reconstruction_session_stats(
                    &session_id,
                    asset_ids.len() as i32,
                    mv_out.sfm.cameras.len() as i32,
                    mv_out.sfm.points.len() as i32,
                    Some(mv_out.sfm.mean_reprojection_error_px),
                    "succeeded",
                    serde_json::json!({ "diagnostics": mv_out.sfm.diagnostics }),
                )
                .await;

            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "photogrammetry",
                "photogrammetry",
                &mv_out.mesh,
            )
            .await?;
            Ok(serde_json::json!({
                "outputs": saved,
                "registered_cameras": mv_out.sfm.cameras.len(),
                "sparse_points": mv_out.sfm.points.len(),
                "mean_reprojection_error_px": mv_out.sfm.mean_reprojection_error_px,
                "used_external_colmap": mv_out.used_external_colmap
            }))
        }
        "video_to_3d" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(&asset, &["video"], "a video (MP4/MOV)")?;
            let session_id = db
                .create_reconstruction_session(&job.id, &job.owner_id, "video_to_3d")
                .await?;
            broker
                .report_progress(
                    &job.id,
                    20,
                    "Extracting video keyframes via FFmpeg",
                    serde_json::json!({}),
                )
                .await?;
            let ext = Path::new(&asset.filename)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("mp4")
                .to_string();
            let ffmpeg_bin = cfg.ffmpeg_bin.clone();
            let colmap_bin = cfg.colmap_bin.clone();
            let work_dir = std::env::temp_dir().join(format!("ar_vid_{}", Uuid::now_v7()));

            let mv_out = tokio::task::spawn_blocking(move || {
                let res = (|| {
                    let frames =
                        extract_frames_with_ffmpeg(&ffmpeg_bin, &bytes, &ext, &work_dir, 24)?;
                    let views = select_keyframes(&frames, &KeyframeConfig::default())?;
                    reconstruct_multiview_mesh(&views, true, &colmap_bin)
                })();
                let _ = std::fs::remove_dir_all(&work_dir);
                res
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            let _ = db
                .update_reconstruction_session_stats(
                    &session_id,
                    mv_out.sfm.cameras.len() as i32,
                    mv_out.sfm.cameras.len() as i32,
                    mv_out.sfm.points.len() as i32,
                    Some(mv_out.sfm.mean_reprojection_error_px),
                    "succeeded",
                    serde_json::json!({ "diagnostics": mv_out.sfm.diagnostics }),
                )
                .await;

            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "video_to_3d",
                "video_to_3d",
                &mv_out.mesh,
            )
            .await?;
            Ok(serde_json::json!({
                "outputs": saved,
                "registered_cameras": mv_out.sfm.cameras.len(),
                "sparse_points": mv_out.sfm.points.len(),
            }))
        }
        "gaussian_splat" | "splat" => {
            let asset_ids: Vec<String> = input
                .get("asset_ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .or_else(|| payload_str("asset_id").map(|id| vec![id]))
                .unwrap_or_default();
            if asset_ids.is_empty() {
                return Err(ArError::Validation(
                    "gaussian_splat requires an uploaded .ply/.spz asset or >= 2 multi-view images"
                        .into(),
                ));
            }

            let proj = job.project_id.as_deref();
            if asset_ids.len() == 1 {
                let (asset, bytes) =
                    load_user_asset_bytes(db, storage, &asset_ids[0], &job.owner_id).await?;
                broker
                    .report_progress(
                        &job.id,
                        30,
                        "Processing Gaussian Splat cloud (.spz / .ply)",
                        serde_json::json!({}),
                    )
                    .await?;
                let is_spz = asset.filename.to_lowercase().ends_with(".spz");
                let cloud = if is_spz {
                    GaussianSplatCloud::from_spz_bytes(&bytes)?
                } else {
                    let mesh = load_mesh_bytes(&asset.filename, &bytes)?;
                    let pts: Vec<SparsePoint> = mesh
                        .vertices
                        .iter()
                        .take(50_000)
                        .map(|v| SparsePoint {
                            position: v.position,
                            color_rgb: [
                                (v.color[0] * 255.0).round() as u8,
                                (v.color[1] * 255.0).round() as u8,
                                (v.color[2] * 255.0).round() as u8,
                            ],
                            track_len: 2,
                            error_px: 0.5,
                        })
                        .collect();
                    GaussianSplatCloud::from_sparse_points(&pts)?
                };
                let spz_bytes = cloud.to_spz_bytes()?;
                let ply_bytes = cloud.to_ply_bytes();
                let spz_asset = persist_asset_bytes(
                    db,
                    storage,
                    &job.owner_id,
                    proj,
                    "splat_cloud.spz",
                    "gaussian_splat",
                    "application/x-spz",
                    spz_bytes,
                )
                .await?;
                let ply_asset = persist_asset_bytes(
                    db,
                    storage,
                    &job.owner_id,
                    proj,
                    "splat_cloud.ply",
                    "gaussian_splat",
                    "application/x-ply",
                    ply_bytes,
                )
                .await?;
                if let Some(exp_id) = job.experience_id.as_deref() {
                    let _ = db
                        .update_experience_for_owner(
                            exp_id,
                            &job.owner_id,
                            None,
                            None,
                            Some(&spz_asset.id),
                            None,
                            None,
                            None,
                            None,
                        )
                        .await;
                }
                return Ok(serde_json::json!({
                    "spz_asset_id": spz_asset.id,
                    "ply_asset_id": ply_asset.id,
                    "splat_count": cloud.splats.len()
                }));
            }

            broker
                .report_progress(
                    &job.id,
                    25,
                    "Running SfM + differentiable 3D Gaussian Splat training",
                    serde_json::json!({}),
                )
                .await?;
            let mut views = Vec::with_capacity(asset_ids.len());
            for (idx, aid) in asset_ids.iter().enumerate() {
                check_cancelled(db, broker, &job.id).await?;
                let (asset, bytes) = load_user_asset_bytes(db, storage, aid, &job.owner_id).await?;
                ensure_asset_kind(&asset, &["image"], "an image (PNG/JPEG/WebP)")?;
                let img = image::load_from_memory(&bytes)
                    .map_err(|e| ArError::UnsupportedMediaType(e.to_string()))?;
                let resized = if img.width() > 512 {
                    img.resize(512, 384, image::imageops::FilterType::Triangle)
                } else {
                    img
                };
                let gray = GrayImageF32::from_dynamic(&resized);
                let intrinsics = CameraIntrinsics::from_fov(gray.width, gray.height, 60.0);
                views.push(InputView {
                    id: idx,
                    image: resized,
                    gray,
                    intrinsics,
                });
            }
            let splat_out = tokio::task::spawn_blocking(move || {
                reconstruct_gaussian_splat_from_views(&views, &SplatTrainConfig::default())
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            let spz_asset = persist_asset_bytes(
                db,
                storage,
                &job.owner_id,
                proj,
                "trained_splat.spz",
                "gaussian_splat",
                "application/x-spz",
                splat_out.spz_bytes,
            )
            .await?;
            let ply_asset = persist_asset_bytes(
                db,
                storage,
                &job.owner_id,
                proj,
                "trained_splat.ply",
                "gaussian_splat",
                "application/x-ply",
                splat_out.ply_bytes,
            )
            .await?;
            if let Some(exp_id) = job.experience_id.as_deref() {
                let _ = db
                    .update_experience_for_owner(
                        exp_id,
                        &job.owner_id,
                        None,
                        None,
                        Some(&spz_asset.id),
                        None,
                        None,
                        None,
                        None,
                    )
                    .await;
            }
            Ok(serde_json::json!({
                "spz_asset_id": spz_asset.id,
                "ply_asset_id": ply_asset.id,
                "metrics": splat_out.metrics,
                "registered_cameras": splat_out.sfm.cameras.len()
            }))
        }
        "model_optimize" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            let target_tris = input
                .get("target_triangles")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let ratio = payload_f32("ratio", 0.5);
            broker
                .report_progress(
                    &job.id,
                    30,
                    "Running QEM decimation & vertex-cache optimization",
                    serde_json::json!({}),
                )
                .await?;

            let (before_tris, opt_mesh) = tokio::task::spawn_blocking(move || {
                let loaded = load_mesh_bytes(&asset.filename, &bytes)?;
                let before = loaded.indices.len() / 3;
                let mut m = if let Some(tris) = target_tris {
                    simplify_qem(&loaded, tris.max(12))
                } else {
                    loaded
                };
                m = optimize_mesh_cache(&m, Some(ratio));
                Ok::<(usize, MeshData), ArError>((before, m))
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            let saved = export_and_save_mesh_outputs(
                db,
                storage,
                job,
                "optimized_mesh",
                "optimized",
                &opt_mesh,
            )
            .await?;
            Ok(serde_json::json!({
                "outputs": saved,
                "triangles_before": before_tris,
                "triangles_after": opt_mesh.indices.len() / 3
            }))
        }
        "model_convert" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let target_fmt_str = payload_str("target_format").unwrap_or_else(|| "usdz".to_string());
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            let fmt = match target_fmt_str.to_lowercase().as_str() {
                "glb" => ExportFormat::Glb,
                "gltf" => ExportFormat::Gltf,
                "obj" => ExportFormat::Obj,
                "stl" => ExportFormat::Stl,
                "ply" => ExportFormat::Ply,
                "usdz" => ExportFormat::Usdz,
                other => {
                    return Err(ArError::Validation(format!(
                        "unsupported target format: {other}"
                    )));
                }
            };
            broker
                .report_progress(
                    &job.id,
                    35,
                    "Transcoding 3D asset",
                    serde_json::json!({ "target_format": target_fmt_str }),
                )
                .await?;
            let (out_bytes, report) = tokio::task::spawn_blocking(move || {
                let mesh = load_mesh_bytes(&asset.filename, &bytes)?;
                export_mesh(&mesh, fmt)
            })
            .await
            .map_err(|e| ArError::Internal(e.to_string()))??;

            let ext = target_fmt_str.to_lowercase();
            let mime = match ext.as_str() {
                "glb" => "model/gltf-binary",
                "gltf" => "model/gltf+json",
                "usdz" => "model/vnd.usdz+zip",
                "stl" => "model/stl",
                "obj" => "model/obj",
                "ply" => "application/x-ply",
                _ => "application/octet-stream",
            };
            let converted = persist_asset_bytes(
                db,
                storage,
                &job.owner_id,
                job.project_id.as_deref(),
                &format!("converted.{ext}"),
                "model_3d",
                mime,
                out_bytes,
            )
            .await?;
            Ok(serde_json::json!({
                "asset_id": converted.id,
                "format": ext,
                "report": report
            }))
        }
        "ai_analyze" => {
            let asset_id = payload_str("asset_id")
                .ok_or_else(|| ArError::Validation("missing 'asset_id'".into()))?;
            let prompt = payload_str("prompt");
            let (asset, bytes) =
                load_user_asset_bytes(db, storage, &asset_id, &job.owner_id).await?;
            ensure_asset_kind(&asset, &["image"], "an image (PNG/JPEG/WebP)")?;
            broker
                .report_progress(
                    &job.id,
                    30,
                    "Analyzing image geometry, saliency & lighting",
                    serde_json::json!({}),
                )
                .await?;
            let res = analyze_image_content(registry, &bytes, prompt.as_deref()).await?;
            Ok(serde_json::json!({
                "summary": res.summary,
                "dominant_colors_hex": res.dominant_colors_hex,
                "edge_density": res.edge_density,
                "foreground_coverage": res.foreground_coverage,
                "estimated_lighting": res.estimated_lighting
            }))
        }
        other => Err(ArError::Validation(format!(
            "unsupported job_type: {other}"
        ))),
    }
}

/// Long-running asynchronous worker pool claiming queued jobs with cooperative cancellation & crash recovery.
pub async fn run_worker_loop(
    db: Database,
    storage: Arc<dyn StorageBackend>,
    broker: JobBroker,
    cfg: PlatformConfig,
    shutdown: CancellationToken,
) {
    let worker_id = format!("worker-{}", Uuid::new_v4());
    let registry = Arc::new(
        ModelRegistry::load_from_dir(&cfg.models_dir, cfg.allow_unverified_models).unwrap_or_else(
            |_| ModelRegistry::load_from_dir(".", true).expect("fallback empty registry"),
        ),
    );
    for rpt in registry.verify_all() {
        if let Some(spec) = registry.get(&rpt.name) {
            let _ = db
                .upsert_model_registry_entry(&spec.manifest, rpt.sha256_verified)
                .await;
        }
    }

    let permits = Arc::new(Semaphore::new(cfg.worker_concurrency.max(1)));
    let mut recovery_tick = 0_u32;
    info!(%worker_id, concurrency = cfg.worker_concurrency, "AR worker loop started");

    loop {
        if shutdown.is_cancelled() {
            break;
        }
        recovery_tick = recovery_tick.wrapping_add(1);
        if recovery_tick % 30 == 1
            && let Ok(recovered) = db.recover_stale_jobs(120).await
            && recovered > 0
        {
            warn!(recovered, "recovered stale interrupted generation jobs");
        }

        let Ok(permit) = permits.clone().try_acquire_owned() else {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => continue,
            }
        };

        match db.claim_next_queued_job(&worker_id).await {
            Ok(Some(job)) => {
                let db_c = db.clone();
                let storage_c = storage.clone();
                let broker_c = broker.clone();
                let cfg_c = cfg.clone();
                let reg_c = registry.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let job_id = job.id.clone();
                    match execute_job(&db_c, &storage_c, &broker_c, &cfg_c, &reg_c, &job).await {
                        Ok(output) => {
                            let _ = broker_c.complete_success(&job_id, output).await;
                        }
                        Err(err) => {
                            let transient = matches!(err, ArError::ExternalUnavailable(_));
                            let _ = broker_c
                                .complete_failure(&job_id, &err.to_string(), false && transient)
                                .await;
                        }
                    }
                });
            }
            Ok(None) => {
                drop(permit);
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(120)) => {}
                }
            }
            Err(e) => {
                drop(permit);
                error!(error = %e, "worker failed to claim queued job");
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
                }
            }
        }
    }
    info!(%worker_id, "AR worker loop stopped");
}

#[cfg(test)]
mod tests {
    use super::ensure_asset_kind;
    use ar_core::AssetRecord;
    use chrono::Utc;

    fn sample_asset(filename: &str, asset_kind: &str) -> AssetRecord {
        AssetRecord {
            id: "asset-1".to_string(),
            owner_id: "user-1".to_string(),
            project_id: None,
            filename: filename.to_string(),
            asset_kind: asset_kind.to_string(),
            mime_type: "application/octet-stream".to_string(),
            sha256: "0".repeat(64),
            byte_size: 128,
            storage_key: "objects/00/test".to_string(),
            status: "ready".to_string(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn ensure_asset_kind_rejects_model_for_image_pipeline() {
        let model = sample_asset("image_to_3d.glb", "model_3d");
        let err = ensure_asset_kind(&model, &["image"], "an image (PNG/JPEG/WebP)")
            .expect_err("model_3d should be rejected by image pipeline");
        let msg = err.to_string();
        assert!(msg.contains("image_to_3d.glb"));
        assert!(msg.contains("model_3d"));

        let img = sample_asset("photo.png", "image");
        ensure_asset_kind(&img, &["image"], "an image (PNG/JPEG/WebP)").unwrap();
    }
}
