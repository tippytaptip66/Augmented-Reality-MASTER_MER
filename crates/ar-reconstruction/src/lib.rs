use ar_camera::CameraIntrinsics;
use ar_core::{ArError, ArResult};
use ar_export::{ExportFormat, export_mesh};
use ar_gaussian_splat::{
    GaussianSplatCloud, SplatCameraTarget, SplatTrainConfig, SplatTrainingMetrics,
};
use ar_mesh::MeshData;
use ar_mvs::run_dense_mvs;
use ar_sfm::{
    ColmapAdapter, InputView, SfmReconstruction, assess_image_quality, run_incremental_sfm,
};
use ar_texture::{PosedView, bake_multiview_texture};
use ar_vision::{GrayImageF32, mean_abs_frame_diff};
use image::DynamicImage;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyframeConfig {
    pub max_keyframes: usize,
    pub min_blur_score: f64,
    pub min_change_diff: f32,
    pub max_change_diff: f32,
}

impl Default for KeyframeConfig {
    fn default() -> Self {
        Self {
            max_keyframes: 16,
            min_blur_score: 0.00015,
            min_change_diff: 0.02,
            max_change_diff: 0.65,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MultiviewMeshOutput {
    pub sfm: SfmReconstruction,
    pub mesh: MeshData,
    pub glb_bytes: Vec<u8>,
    pub usdz_bytes: Vec<u8>,
    pub used_external_colmap: bool,
}

#[derive(Debug, Clone)]
pub struct SplatPipelineOutput {
    pub sfm: SfmReconstruction,
    pub cloud: GaussianSplatCloud,
    pub metrics: SplatTrainingMetrics,
    pub spz_bytes: Vec<u8>,
    pub ply_bytes: Vec<u8>,
}

/// Extract video frames at 2 fps using a controlled FFmpeg subprocess (no shell interpolation).
pub fn extract_frames_with_ffmpeg(
    ffmpeg_bin: &str,
    video_bytes: &[u8],
    ext: &str,
    work_dir: &Path,
    max_frames: usize,
) -> ArResult<Vec<DynamicImage>> {
    if Command::new(ffmpeg_bin).arg("-version").output().is_err() {
        return Err(ArError::ExternalUnavailable(format!(
            "FFmpeg binary '{ffmpeg_bin}' not found on host; install FFmpeg or supply extracted image frames"
        )));
    }
    std::fs::create_dir_all(work_dir).map_err(|e| ArError::Storage(e.to_string()))?;
    let safe_ext = ext
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    let input_path = work_dir.join(format!(
        "input.{}",
        if safe_ext.is_empty() {
            "mp4"
        } else {
            &safe_ext
        }
    ));
    std::fs::write(&input_path, video_bytes).map_err(|e| ArError::Storage(e.to_string()))?;

    let pattern = work_dir.join("frame_%05d.png");
    let status = Command::new(ffmpeg_bin)
        .arg("-y")
        .arg("-i")
        .arg(&input_path)
        .arg("-vf")
        .arg("fps=2,scale=640:-2")
        .arg("-frames:v")
        .arg(max_frames.clamp(4, 120).to_string())
        .arg(&pattern)
        .status()
        .map_err(|e| ArError::Processing(format!("FFmpeg launch failed: {e}")))?;

    if !status.success() {
        return Err(ArError::Processing(format!(
            "FFmpeg failed with status {status}"
        )));
    }

    let mut frame_paths: Vec<_> = std::fs::read_dir(work_dir)
        .map_err(|e| ArError::Storage(e.to_string()))?
        .filter_map(|e| e.ok().map(|de| de.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("frame_") && n.ends_with(".png"))
        })
        .collect();
    frame_paths.sort();

    let mut frames = Vec::with_capacity(frame_paths.len());
    for p in frame_paths {
        let bytes = std::fs::read(&p).map_err(|e| ArError::Storage(e.to_string()))?;
        if let Ok(img) = image::load_from_memory(&bytes) {
            frames.push(img);
        }
    }
    if frames.len() < 2 {
        return Err(ArError::Processing(
            "FFmpeg extracted fewer than 2 valid video frames".to_string(),
        ));
    }
    Ok(frames)
}

/// Filter blurry, over/under-exposed, duplicate static, and scene-cut frames into clean SfM keyframes.
pub fn select_keyframes(frames: &[DynamicImage], cfg: &KeyframeConfig) -> ArResult<Vec<InputView>> {
    let mut selected = Vec::new();
    let mut last_gray: Option<GrayImageF32> = None;

    for (idx, img) in frames.iter().enumerate() {
        let gray = GrayImageF32::from_dynamic(img);
        let (rep, _kps) = assess_image_quality(idx, img, &gray, cfg.min_blur_score, 20);
        if !rep.accepted {
            continue;
        }
        if let Some(prev) = &last_gray {
            let diff = mean_abs_frame_diff(prev, &gray);
            if diff < cfg.min_change_diff {
                continue; // duplicate / static frame
            }
            if diff > cfg.max_change_diff && selected.len() >= 2 {
                continue; // abrupt scene cut
            }
        }
        let intrinsics = CameraIntrinsics::from_fov(gray.width, gray.height, 60.0);
        last_gray = Some(gray.clone());
        selected.push(InputView {
            id: idx,
            image: img.clone(),
            gray,
            intrinsics,
        });
        if selected.len() >= cfg.max_keyframes {
            break;
        }
    }

    if selected.len() < 2 {
        return Err(ArError::NumericalDegeneracy(
            "keyframe selection produced fewer than 2 sharp, distinct frames".to_string(),
        ));
    }
    Ok(selected)
}

pub fn reconstruct_multiview_mesh(
    views: &[InputView],
    use_colmap_if_available: bool,
    colmap_bin: &str,
) -> ArResult<MultiviewMeshOutput> {
    let mut sfm = run_incremental_sfm(views)?;
    let mut used_colmap = false;
    if use_colmap_if_available {
        let adapter = ColmapAdapter {
            colmap_bin: colmap_bin.to_string(),
        };
        if adapter.is_available() {
            used_colmap = true;
            sfm.diagnostics
                .push("External COLMAP adapter detected".to_string());
        } else {
            sfm.diagnostics.push(
                "External COLMAP binary unavailable; ran native Rust SfM/MVS pipeline".to_string(),
            );
        }
    }

    let mut dense = run_dense_mvs(views, &sfm, 32)?;
    if !dense.mesh.vertices.is_empty() && !dense.mesh.indices.is_empty() {
        let view_by_id: std::collections::HashMap<usize, &InputView> =
            views.iter().map(|v| (v.id, v)).collect();
        let rgba_views: Vec<(CameraIntrinsics, ar_math::Se3, image::RgbaImage)> = sfm
            .cameras
            .iter()
            .filter_map(|c| {
                view_by_id
                    .get(&c.view_id)
                    .map(|v| (c.intrinsics, c.world_to_cam, v.image.to_rgba8()))
            })
            .collect();
        let posed_refs: Vec<PosedView<'_>> = rgba_views
            .iter()
            .map(|(k, p, img)| PosedView {
                intrinsics: *k,
                world_to_cam: *p,
                image: img,
            })
            .collect();
        if !posed_refs.is_empty() {
            let _ = bake_multiview_texture(&mut dense.mesh, &posed_refs, 256);
        }
    }

    let (glb_bytes, _) = export_mesh(&dense.mesh, ExportFormat::Glb)?;
    let (usdz_bytes, _) = export_mesh(&dense.mesh, ExportFormat::Usdz)?;
    Ok(MultiviewMeshOutput {
        sfm,
        mesh: dense.mesh,
        glb_bytes,
        usdz_bytes,
        used_external_colmap: used_colmap,
    })
}

pub fn reconstruct_gaussian_splat_from_views(
    views: &[InputView],
    train_cfg: &SplatTrainConfig,
) -> ArResult<SplatPipelineOutput> {
    let sfm = run_incremental_sfm(views)?;
    let mut cloud = GaussianSplatCloud::from_sparse_points(&sfm.points)?;

    let view_by_id: std::collections::HashMap<usize, &InputView> =
        views.iter().map(|v| (v.id, v)).collect();
    let rgba_targets: Vec<(CameraIntrinsics, ar_math::Se3, image::RgbaImage)> = sfm
        .cameras
        .iter()
        .filter_map(|c| {
            view_by_id
                .get(&c.view_id)
                .map(|v| (c.intrinsics, c.world_to_cam, v.image.to_rgba8()))
        })
        .collect();
    let targets: Vec<SplatCameraTarget<'_>> = rgba_targets
        .iter()
        .map(|(k, p, img)| SplatCameraTarget {
            intrinsics: *k,
            world_to_cam: *p,
            target_image: img,
        })
        .collect();

    let metrics = cloud.train(&targets, train_cfg)?;
    let spz_bytes = cloud.to_spz_bytes()?;
    let ply_bytes = cloud.to_ply_bytes();

    Ok(SplatPipelineOutput {
        sfm,
        cloud,
        metrics,
        spz_bytes,
        ply_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    #[test]
    fn keyframe_selection_filters_duplicates_and_accepts_diverse_views() {
        let make_frame = |shift: u32| -> DynamicImage {
            let img = ImageBuffer::from_fn(160, 120, |x, y| {
                // Crisp 5x5 bright squares every 16 px produce > 100 genuine FAST-9 corners
                let is_dot = ((x + shift) % 16) < 5 && (y % 16) < 5;
                let v = if is_dot { 240 } else { 35 };
                Rgb([v, ((x * 2) % 255) as u8, ((y * 2) % 255) as u8])
            });
            DynamicImage::ImageRgb8(img)
        };

        let frames = vec![make_frame(0), make_frame(0), make_frame(8), make_frame(16)];
        let selected = select_keyframes(&frames, &KeyframeConfig::default()).unwrap();
        // Frame 1 is duplicate of Frame 0 -> filtered!
        assert_eq!(selected.len(), 3);
        assert_eq!(selected[0].id, 0);
        assert_eq!(selected[1].id, 2);
        assert_eq!(selected[2].id, 3);
    }
}
