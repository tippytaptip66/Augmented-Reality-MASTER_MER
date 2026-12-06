# AI Model Architecture & Evaluation (`MODEL_ARCHITECTURE.md`)

## 1. Evaluation of Openly Available Models

We evaluated candidate open-source/open-weight models across single-image-to-3D, segmentation, monocular depth estimation, and facial landmark tracking against strict **license**, **VRAM/CPU budget**, and **Rust runtime compatibility (`ort` / `burn` / `candle`)** criteria.

### 1.1 Single-Image-to-3D Candidates

| Model | Architecture | Weights & Repo | License | Est. VRAM / Latency | Geometry & Texture Quality | Rust / ONNX Compatibility |
|---|---|---|---|---|---|---|
| **TripoSR** (Selected Baseline) | DINOv1 ViT-B/16 image encoder + Large Reconstruction Model (LRM) transformer decoder -> $3\times 32\times 32$ Triplane NeRF MLP -> Marching Cubes | `stabilityai/TripoSR` (MIT) | **MIT** | ~6 GB VRAM; CPU feasible in ~8–25s per object | Good coarse watertight mesh + vertex colors; unseen backside inferred/smoothed | High: standard ViT + Cross-Attention + Triplane MLP; exportable to ONNX/Safetensors (`ort` / `candle`) |
| **Stable Fast 3D (SF3D)** | DINOv2 encoder + Triplane + DMTet differentiable marching tetrahedra + UV/PBR texture prediction | `stabilityai/stable-fast-3d` | **Stability AI Community License** (<$1M rev) | ~6 GB VRAM; ~0.5–2s GPU | Crisp UV-unwrapped PBR mesh | Moderate/Low: custom CUDA extensions (`nvdiffrast`/DMTet) not portable to ONNX/CPU |
| **InstantMesh** | Multi-view diffusion (Zero123++) + LRM sparse-view FlexiCubes | `TencentARC/InstantMesh` | **Apache 2.0** | ~12–16 GB VRAM | High multi-view consistency | Low: multi-step diffusion UNet + FlexiCubes ops hard to lower statically |
| **OpenLRM** | ViT + Triplane Transformer LRM | `3DTopia/OpenLRM` | **Apache 2.0** | ~8–12 GB VRAM | Good canonical objects | Moderate: ONNX export possible for encoder/triplane |
| **Wonder3D / Zero123++** | Cross-domain multi-view diffusion + NeuS/SDF | Various (`CVPR/GitHub`) | MIT / Apache 2.0 | ~10–16 GB VRAM | Detailed multi-view normals | Low: iterative UNet sampling latency prohibitive on CPU |
| **TRELLIS / TRELLIS.2** | Structured Latents (SLAT) sparse-voxel rectified flow + multi-decoder (Mesh/3DGS/RF) | `microsoft/TRELLIS` | **MIT** | 16–24 GB+ VRAM | State-of-the-art detail & materials | Low: sparse attention + `nvdiffrast` CUDA dependencies |

### 1.2 Object Segmentation & Background Removal

| Model | Architecture | License | Rust Runtime Support | Selected Role |
|---|---|---|---|---|
| **U2-Net / U2-Net-P** | Nested U-Net salient object segmentation ($320\times 320$) | **Apache 2.0** | **High** (`ort` ONNX & `burn-onnx` static ops) | Primary default foreground matte extractor |
| **MobileSAM** | Distilled TinyViT image encoder + lightweight prompt mask decoder | **Apache 2.0** | **High** (`ort` two-stage ONNX export) | Interactive click/box-prompted segmentation |
| **SAM 2** | Hiera backbone + streaming memory attention | **Apache 2.0** | **Moderate** (heavy memory attention export) | Optional offline/GPU video mask adapter |

### 1.3 Monocular Depth Estimation

| Model | Architecture | License | Rust Runtime Support | Selected Role |
|---|---|---|---|---|
| **Depth Anything V2 Small (ViT-S)** | DINOv2-Small encoder + DPT decoder | **Apache 2.0** (Base/Large/Giant are CC-BY-NC-4.0!) | **High** (native `candle_transformers::models::depth_anything_v2` AND `ort` ONNX) | **Selected commercial-safe baseline** |
| **MiDaS v2.1 Small / DPT** | EfficientNet-Lite3 / ViT + multi-scale fusion | **MIT** | **High** (`ort` ONNX) | Legacy fallback |

### 1.4 Face Tracking

| Model | Architecture | License | Rust Runtime Support | Selected Role |
|---|---|---|---|---|
| **MediaPipe FaceLandmarker (BlazeFace + 478-landmark mesh)** | Lightweight SSD detector + landmark regression CNN | **Apache 2.0** | **High** (`ort` ONNX for BlazeFace + FaceMesh / browser MediaPipe WASM) | Browser & native AR Face accessory anchoring |

---

## 2. Selected Generation & Inference Pipeline (`ar-image-to-3d`)

```
Input Image
 -> Magic-byte & dimension validation (ar-storage)
 -> Foreground Segmentation (U2-Net / MobileSAM via ort/burn; or pure-Rust GrabCut-style color+edge saliency baseline when ONNX weights are absent)
 -> Alpha Matting & Foreground Extraction (guided feathering + bounding-box centering + 85% canonical fill)
 -> Monocular Depth Estimation (Depth Anything V2 Small via candle/ort; or gradient-guided shape-from-shading depth baseline)
 -> Single-Image-to-3D Reconstruction:
      [Tier A: Loaded TripoSR ONNX/Safetensors weights -> ViT Encoder -> Triplane Latents -> NeRF Density/Color Query -> Marching Cubes]
      [Tier B: Pure-Rust Deterministic Depth-to-Symmetric-TSDF Reconstruction -> Isosurface Extraction via Marching Cubes -> Projected Front/Back Texture Baking]
 -> Mesh Cleanup, QEM Simplification & Normal/Tangent Generation (ar-mesh)
 -> GLB / USDZ Export (ar-export)
```

> **Architectural Integrity Guarantee**: Even when optional external `.onnx` / `.safetensors` weights are not yet downloaded onto disk, **Tier B never returns a generic cube, sphere, or placeholder**—it runs genuine foreground segmentation, depth estimation, voxel signed-distance-field sculpting with back-face thickness symmetry, Marching Cubes isosurface extraction, QEM simplification, and image-projected UV/vertex-color baking. When verified weights are installed via `models/manifests/`, Tier A executes full neural inference seamlessly via `ort` / `candle` / `burn`.

> **Geometric Honesty Notice**: Single-image 3D reconstruction inherently infers occluded/backside geometry from learned priors or symmetry assumptions and **cannot guarantee metric accuracy or unseen geometric fidelity**. Likewise, relative monocular depth is **not** calibrated metric distance without known reference scale or multi-view/LiDAR calibration.
