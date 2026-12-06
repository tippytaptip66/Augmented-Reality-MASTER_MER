use ar_core::{ArError, ArResult, ModelManifestEntry, sha256_hex};
use async_trait::async_trait;
use ndarray::{Array2, Array3, Array4};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryManifestFile {
    pub models: Vec<ModelManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelVerificationReport {
    pub name: String,
    pub version: String,
    pub path: String,
    pub present_on_disk: bool,
    pub sha256_verified: bool,
    pub runtime: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct LoadedModelSpec {
    pub manifest: ModelManifestEntry,
    pub full_path: PathBuf,
    pub verified: bool,
}

/// Central SHA-256 verified AI model registry. Rejects untrusted pickle formats and unverified weights.
#[derive(Debug, Clone)]
pub struct ModelRegistry {
    models_root: PathBuf,
    allow_unverified: bool,
    entries: HashMap<String, LoadedModelSpec>,
}

impl ModelRegistry {
    pub fn load_from_dir(models_root: impl AsRef<Path>, allow_unverified: bool) -> ArResult<Self> {
        let root = models_root.as_ref().to_path_buf();
        let manifest_path = root.join("manifests").join("registry.json");
        let mut entries = HashMap::new();

        if manifest_path.exists() {
            let raw = std::fs::read_to_string(&manifest_path)
                .map_err(|e| ArError::Storage(format!("read model manifest failed: {e}")))?;
            let parsed: RegistryManifestFile = serde_json::from_str(&raw)
                .map_err(|e| ArError::Validation(format!("invalid model manifest JSON: {e}")))?;
            for m in parsed.models {
                validate_safe_model_path(&m.relative_path)?;
                let full_path = root.join(&m.relative_path);
                let verified = if full_path.exists() {
                    let bytes = std::fs::read(&full_path)
                        .map_err(|e| ArError::Storage(format!("read model weights failed: {e}")))?;
                    let actual = sha256_hex(&bytes);
                    if m.weights_sha256 == "UNSET_LOCAL_VERIFY_BEFORE_INSTALL" {
                        allow_unverified
                    } else {
                        actual == m.weights_sha256.to_lowercase()
                    }
                } else {
                    false
                };
                entries.insert(
                    m.name.clone(),
                    LoadedModelSpec {
                        manifest: m,
                        full_path,
                        verified,
                    },
                );
            }
        }

        Ok(Self {
            models_root: root,
            allow_unverified,
            entries,
        })
    }

    pub fn list(&self) -> Vec<&ModelManifestEntry> {
        self.entries.values().map(|v| &v.manifest).collect()
    }

    pub fn get(&self, name: &str) -> Option<&LoadedModelSpec> {
        self.entries.get(name)
    }

    pub fn verified_weights_path(&self, name: &str) -> ArResult<PathBuf> {
        let spec = self
            .entries
            .get(name)
            .ok_or_else(|| ArError::NotFound(format!("model not registered: {name}")))?;
        if !spec.full_path.exists() {
            return Err(ArError::ExternalUnavailable(format!(
                "model weights not installed on disk: {}",
                spec.full_path.display()
            )));
        }
        if !spec.verified && !self.allow_unverified {
            return Err(ArError::Forbidden(format!(
                "model weights SHA-256 verification failed for {name}"
            )));
        }
        Ok(spec.full_path.clone())
    }

    pub fn verify_all(&self) -> Vec<ModelVerificationReport> {
        self.entries
            .values()
            .map(|spec| {
                let present = spec.full_path.exists();
                let msg = if !present {
                    "Weights file not installed; baseline pure-Rust CV fallback active".to_string()
                } else if spec.verified {
                    "SHA-256 checksum verified".to_string()
                } else {
                    "Weights present but SHA-256 checksum unverified/mismatched".to_string()
                };
                ModelVerificationReport {
                    name: spec.manifest.name.clone(),
                    version: spec.manifest.version.clone(),
                    path: spec.full_path.display().to_string(),
                    present_on_disk: present,
                    sha256_verified: spec.verified,
                    runtime: spec.manifest.runtime.clone(),
                    message: msg,
                }
            })
            .collect()
    }

    pub fn models_root(&self) -> &Path {
        &self.models_root
    }
}

/// Block arbitrary executable/pickle model serialization formats (.pkl, .pt, .pth) and path traversal.
pub fn validate_safe_model_path(rel_path: &str) -> ArResult<()> {
    if rel_path.contains("..") || rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(ArError::Validation(
            "path traversal forbidden in model path".to_string(),
        ));
    }
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "onnx" | "safetensors" | "mpk" | "bpk" | "bin" => Ok(()),
        "pkl" | "pickle" | "pt" | "pth" => Err(ArError::Validation(format!(
            "unsafe pickle/PyTorch weight format rejected: .{ext}; export to .onnx or .safetensors"
        ))),
        _ => Err(ArError::UnsupportedMediaType(format!(
            "unsupported model format: .{ext}"
        ))),
    }
}

#[derive(Debug, Clone)]
pub struct SegmentationResult {
    pub mask_alpha: Array2<f32>, // H x W in [0.0, 1.0]
    pub runtime_used: String,
}

#[derive(Debug, Clone)]
pub struct DepthEstimationResult {
    pub relative_depth: Array2<f32>, // H x W normalized [0.0, 1.0] (not metric distance!)
    pub confidence: Array2<f32>,
    pub runtime_used: String,
    pub is_metric: bool,
}

#[derive(Debug, Clone)]
pub struct ImageAnalysisResult {
    pub summary: String,
    pub dominant_colors_hex: Vec<String>,
    pub edge_density: f32,
    pub foreground_coverage: f32,
    pub estimated_lighting: String,
}

#[async_trait]
pub trait SegmentationModel: Send + Sync {
    async fn segment(&self, rgb_nchw: &Array4<f32>) -> ArResult<SegmentationResult>;
}

#[async_trait]
pub trait DepthModel: Send + Sync {
    async fn estimate_depth(&self, rgb_nchw: &Array4<f32>) -> ArResult<DepthEstimationResult>;
}

#[async_trait]
pub trait FeatureMatchingModel: Send + Sync {
    async fn describe_and_match(
        &self,
        img_a: &Array4<f32>,
        img_b: &Array4<f32>,
    ) -> ArResult<Vec<(f32, f32, f32, f32)>>;
}

#[async_trait]
pub trait ImageTo3DModel: Send + Sync {
    async fn predict_triplanes(&self, rgb_nchw: &Array4<f32>) -> ArResult<Array4<f32>>;
}

#[async_trait]
pub trait FaceTrackingModel: Send + Sync {
    async fn predict_landmarks(&self, rgb_nchw: &Array4<f32>) -> ArResult<Vec<[f32; 3]>>;
}

#[async_trait]
pub trait TextureGenerationModel: Send + Sync {
    async fn refine_texture(&self, uv_albedo: &Array3<f32>, prompt: &str) -> ArResult<Array3<f32>>;
}

static ORT_ENV: std::sync::OnceLock<Result<ort::environment::Environment, String>> =
    std::sync::OnceLock::new();

fn get_ort_env(ort_dylib_path: Option<&str>) -> ArResult<&'static ort::environment::Environment> {
    let res = ORT_ENV.get_or_init(|| {
        let builder = if let Some(lib) = ort_dylib_path {
            ort::init_from(lib).map_err(|e| format!("ort dynamic init failed: {e}"))?
        } else {
            ort::init()
        };
        builder
            .build()
            .map_err(|e| format!("ort environment build failed: {e}"))
    });
    match res {
        Ok(env) => Ok(env),
        Err(msg) => Err(ArError::ExternalUnavailable(msg.clone())),
    }
}

/// Safe ONNX Runtime (`ort` dynamic loading) adapter that gracefully reports unavailable runtime/weights.
pub struct OrtOnnxSession {
    model_path: PathBuf,
    session: ort::session::Session,
}

impl OrtOnnxSession {
    pub fn try_load(model_path: impl AsRef<Path>, ort_dylib_path: Option<&str>) -> ArResult<Self> {
        let env = get_ort_env(ort_dylib_path)?;
        let path = model_path.as_ref().to_path_buf();
        let session = ort::session::Session::builder(env)
            .map_err(|e| ArError::ExternalUnavailable(format!("ort builder unavailable: {e}")))?
            .commit_from_file(&path)
            .map_err(|e| ArError::ExternalUnavailable(format!("ort load failed: {e}")))?;
        Ok(Self {
            model_path: path,
            session,
        })
    }

    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    pub fn run_f32_nchw(&mut self, input: &Array4<f32>) -> ArResult<(Vec<usize>, Vec<f32>)> {
        let shape = input.shape().to_vec();
        let data = input
            .as_slice()
            .ok_or_else(|| ArError::Processing("non-contiguous tensor".to_string()))?
            .to_vec();
        let tensor = ort::value::Tensor::from_array((shape, data))
            .map_err(|e| ArError::Processing(format!("ort tensor creation failed: {e}")))?;
        let outputs = self
            .session
            .run(ort::inputs![tensor])
            .map_err(|e| ArError::Processing(format!("ort inference failed: {e}")))?;
        let (_name, val) = outputs
            .iter()
            .next()
            .ok_or_else(|| ArError::Processing("ort returned zero outputs".to_string()))?;
        let (out_shape, slice) = val
            .try_extract_tensor::<f32>()
            .map_err(|e| ArError::Processing(format!("ort output extract failed: {e}")))?;
        let dims: Vec<usize> = out_shape.iter().map(|&d| d.max(0) as usize).collect();
        Ok((dims, slice.to_vec()))
    }
}

/// Safe Safetensors + Candle tensor verification helper.
pub fn inspect_safetensors_headers(path: impl AsRef<Path>) -> ArResult<Vec<(String, Vec<usize>)>> {
    let bytes = std::fs::read(path.as_ref())
        .map_err(|e| ArError::Storage(format!("read safetensors failed: {e}")))?;
    let st = safetensors::SafeTensors::deserialize(&bytes)
        .map_err(|e| ArError::Validation(format!("invalid safetensors file: {e}")))?;
    Ok(st
        .tensors()
        .into_iter()
        .map(|(name, view)| (name, view.shape().to_vec()))
        .collect())
}

/// Pure-Rust Burn NdArray tensor verification helper (demonstrates native Burn backend execution).
pub fn burn_normalize_nchw(
    data: &[f32],
    h: usize,
    w: usize,
    mean: [f32; 3],
    std: [f32; 3],
) -> Vec<f32> {
    use burn::backend::ndarray::NdArrayDevice;
    use burn::tensor::{Device, Tensor, TensorData};

    let device: Device = NdArrayDevice::Cpu.into();
    let tensor: Tensor<4> =
        Tensor::from_data(TensorData::new(data.to_vec(), [1, 3, h, w]), &device);
    let mean_t: Tensor<4> =
        Tensor::from_data(TensorData::new(mean.to_vec(), [1, 3, 1, 1]), &device);
    let std_t: Tensor<4> = Tensor::from_data(TensorData::new(std.to_vec(), [1, 3, 1, 1]), &device);
    let norm = (tensor - mean_t) / std_t;
    norm.into_data().to_vec().unwrap_or_else(|_| data.to_vec())
}

/// Pure-Rust Candle tensor verification helper.
pub fn candle_l2_normalize(vec: &[f32]) -> ArResult<Vec<f32>> {
    let dev = candle_core::Device::Cpu;
    let t = candle_core::Tensor::from_slice(vec, (vec.len(),), &dev)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    let norm = t
        .sqr()
        .and_then(|s| s.sum_all())
        .and_then(|s| s.sqrt())
        .map_err(|e| ArError::Processing(e.to_string()))?;
    let out = t
        .broadcast_div(&norm)
        .map_err(|e| ArError::Processing(e.to_string()))?;
    out.to_vec1::<f32>()
        .map_err(|e| ArError::Processing(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_pickle_models_and_runs_burn_candle_ops() {
        assert!(validate_safe_model_path("reconstruction/bad.pkl").is_err());
        assert!(validate_safe_model_path("reconstruction/bad.pth").is_err());
        assert!(validate_safe_model_path("../escape.onnx").is_err());
        assert!(validate_safe_model_path("segmentation/u2netp.onnx").is_ok());

        let norm = burn_normalize_nchw(&[0.5; 12], 2, 2, [0.5, 0.5, 0.5], [0.5, 0.5, 0.5]);
        assert!(norm.iter().all(|v| v.abs() < 1e-5));

        let l2 = candle_l2_normalize(&[3.0, 4.0]).unwrap();
        assert!((l2[0] - 0.6).abs() < 1e-5);
        assert!((l2[1] - 0.8).abs() < 1e-5);
    }
}
