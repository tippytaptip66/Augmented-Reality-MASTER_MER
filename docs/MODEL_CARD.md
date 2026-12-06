# AI Model Cards & Dataset Registry (`MODEL_CARD.md`)

## 1. Model Manifest Security Policy (`models/manifests/`)

Every model registered in `ar-inference` and the `model_registry` database table must pass strict manifest validation:
1. **Immutable SHA-256 Weight Checksum**: Verified before loading into `ort`, `candle`, or `burn`. Unverified downloads (`AR_ALLOW_UNVERIFIED_MODELS=false`) are rejected.
2. **Safe Serialization Only**: Only `.onnx`, `.safetensors`, and Burn `.mpk`/`.bpk` binary weight formats are permitted. Arbitrary executable formats (`.pkl`, `.pt`/`.pth` pickle payloads) are **explicitly blocked**.
3. **Explicit I/O Contracts**: Every manifest declares exact input/output tensor shapes, data types (`f32`/`f16`/`u8`), channel ordering (`NCHW`), ImageNet/custom mean-std normalization, minimum RAM/VRAM, and known failure modes.

---

## 2. Registered Model Cards

### 2.1 `u2netp-salient-seg` (v1.0.0)
- **Task**: Foreground Salient Object Segmentation (`SegmentationModel`)
- **Architecture**: U2-Net-P (4.7 MB lightweight nested U-Net)
- **Origin / License**: `xuebinqin/U-2-Net` — **Apache 2.0**
- **Input Tensor**: `[1, 3, 320, 320]` `f32`, RGB normalized with `mean=[0.485, 0.456, 0.406]`, `std=[0.229, 0.224, 0.225]`
- **Output Tensor**: `[1, 1, 320, 320]` `f32` sigmoid foreground probability matte
- **Hardware Minimum**: 2 CPU cores, 512 MB RAM (or DirectML/WebGPU)
- **Known Limitations**: Struggles with multi-object clutter lacking clear central saliency, thin transparent glass, or foreground colors identical to background.

### 2.2 `mobilesam-vit-tiny` (v1.0.0)
- **Task**: Interactive Prompted Segmentation (`SegmentationModel`)
- **Architecture**: Distilled TinyViT encoder (`[1, 3, 1024, 1024]`) + SAM mask decoder
- **Origin / License**: `ChaoningZhang/MobileSAM` — **Apache 2.0**
- **Hardware Minimum**: 4 CPU cores / 2 GB RAM
- **Known Limitations**: Thin hair/fur edges benefit from guided-filter alpha postprocessing.

### 2.3 `depth-anything-v2-small` (v2.0.0)
- **Task**: Monocular Relative Depth Estimation (`DepthModel`)
- **Architecture**: DINOv2 ViT-S/14 + DPT head (24.8M parameters)
- **Origin / License**: `DepthAnything/Depth-Anything-V2` (Small variant) — **Apache 2.0** (Base/Large excluded due to CC-BY-NC-4.0)
- **Input Tensor**: `[1, 3, 518, 518]` `f32` (multiples of 14), ImageNet normalization
- **Output Tensor**: `[1, 1, 518, 518]` `f32` affine-invariant inverse relative depth
- **Hardware Minimum**: 4 CPU cores / 2 GB RAM (supported via `candle-transformers` native Rust or `ort` ONNX)
- **Known Limitations**: Output is affine-invariant (unknown scale & shift); **never** interpret raw predictions as metric meters without external scale calibration.

### 2.4 `triposr-base` (v1.0.0)
- **Task**: Single-Image-to-3D Reconstruction (`ImageTo3DModel`)
- **Architecture**: DINO ViT-B/16 + Triplane Transformer Decoder + NeRF Density/Color MLP
- **Origin / License**: `stabilityai/TripoSR` — **MIT**
- **Input Tensor**: `[1, 3, 512, 512]` `f32` RGBA foreground-isolated centered crop on neutral gray `(0.5, 0.5, 0.5)`
- **Output**: Triplane latent `[1, 3, 40, 64, 64]` `f32` queried on $128^3$–$256^3$ voxel grid -> Marching Cubes mesh + vertex colors
- **Hardware Minimum**: 6 GB VRAM (GPU recommended) or 16 GB RAM CPU (slow)
- **Offline Conversion Requirement**: Exporting official PyTorch TripoSR checkpoints to ONNX/Safetensors requires an offline Python script (`scripts/export_models.py`, documented separately and **not** a runtime server dependency).
- **Known Limitations**: Unseen rear surfaces and cavities are hallucinated from dataset priors; lacks thin-shell precision and high-res PBR roughness/metallic maps.

### 2.5 `facelandmarker-lite` (v1.0.0)
- **Task**: Facial Landmark & Blendshape Tracking (`FaceTrackingModel`)
- **Architecture**: BlazeFace short-range detector (`128x128`) + 478-point FaceMesh (`192x192`)
- **Origin / License**: Google MediaPipe — **Apache 2.0**
- **Known Limitations**: Degrades beyond $\pm 45^\circ$ yaw occlusion or severe low-light motion blur.

---

## 3. Research & Evaluation Datasets

| Dataset | Domain | License / Access Conditions | Storage / Hardware Note |
|---|---|---|---|
| **Objaverse / Objaverse-XL** | Single-image-to-3D, multi-view rendering | ODC-By 1.0 (individual assets vary: CC-BY/CC0) | Very large (>1 TB full); do **not** auto-download; use small curated subsets only after storage verification. |
| **ShapeNetCore** | Canonical 3D object priors | Non-commercial research terms (registration required) | Restricted to non-commercial academic evaluation. |
| **CO3D (Common Objects in 3D)** | Multi-view object capture & SfM/3DGS | BSD / Academic research | ~5 TB full; fetch single category sequences only when explicitly requested. |
| **DTU MVS** | Photogrammetry / MVS / Surface accuracy | Academic MVS benchmark | ~50 GB; evaluated with Chamfer distance & F-score. |
| **Tanks and Temples** | SfM / MVS / 3DGS large scenes | Academic benchmark | Evaluated with PSNR, SSIM, LPIPS, and F-score. |
| **ScanNet** | RGB-D SLAM & Trajectory | ScanNet Terms of Use (signed agreement) | Evaluated with ATE & RPE. |

---

## 4. Training, Fine-Tuning & Evaluation Protocol (`burn`)

- **Baseline Strategy**: Start with pretrained open-weight baselines (`u2netp`, `depth-anything-v2-small`, `triposr`) rather than training from scratch on unavailable datasets.
- **Fine-Tuning Support**: `ar-gaussian-splat` performs per-scene 3DGS optimization (Adam, $\mathcal{L} = 0.8 \mathcal{L}_1 + 0.2 (1-\operatorname{SSIM})$, cosine/exponential LR schedule on positions, gradient clipping, periodic holdout-view validation PSNR/SSIM to detect overfitting/floater artifacts).
- **Evaluated Metrics**: IoU (segmentation), Chamfer Distance & F-score (3D geometry), PSNR / SSIM / LPIPS (novel-view synthesis), ATE / RPE (SLAM camera pose trajectory), latency (ms), peak RAM/VRAM, and frame rate (FPS). **Only measured results are reported in `BENCHMARKS.md`.**
