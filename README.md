# Self-Hosted Rust Augmented Reality & Spatial Web Platform

An independent, Rust-first, self-hostable Augmented Reality creation, 3D reconstruction, Gaussian Splatting, and dynamic WebAR / QR delivery platform built without runtime dependencies on Python, Node.js, or external SaaS backends.

> **Clean-Room Disclaimer**: Designed from clean-room investigation of public `https://ar-code.com/` documentation, WebAR asset specifications, and published computer-vision literature. Zero proprietary source code, database schemas, or weights were extracted or copied.

---

## Architecture Overview

```mermaid
flowchart LR
    Web["apps/web (Leptos WASM + WebXR)"] --> Nginx["infrastructure/nginx"]
    Cli["apps/cli (ar-cli)"] --> API["apps/api (Axum REST + SSE + OpenAPI)"]
    Nginx --> API
    API --> Auth["ar-auth (Argon2id + JWT + RBAC)"]
    API --> DB["ar-database (SQLx: PostgreSQL / SQLite)"]
    API --> Store["ar-storage (S3/MinIO / LocalFs)"]
    API --> Jobs["ar-jobs (Priority Queue + Cancel + Redis)"]
    Jobs --> Worker["apps/worker (ar-worker)"]
    Worker --> CV["ar-camera / ar-vision / ar-sfm / ar-mvs / ar-slam"]
    Worker --> Mesh["ar-mesh / ar-texture / ar-export (GLB/glTF/OBJ/STL/PLY/USDZ)"]
    Worker --> Splat["ar-gaussian-splat (.ply / .spz) + shaders/*.wgsl"]
    Worker --> ML["ar-inference (ONNX Runtime / Burn / Candle) + ar-segmentation"]
    API --> QR["ar-qrcode (EC-H SVG/PNG + rqrr decode verify)"]
    API --> Telemetry["ar-analytics (Salted HMAC-SHA256 IP + UA)"]
```

---

## Workspace Structure (`d:\Users\admin\Downloads\ARgenerator`)

### Applications (`apps/`)
- **`apps/api` (`ar-api`)**: Asynchronous Axum REST server, multipart + resumable upload endpoints, SSE job progress streaming, public `/ar/{experience_id}` device-routed WebAR launcher, OpenAPI 3.1 JSON (`/api/v1/openapi.json`), built-in offline `/docs` viewer, and `/metrics`.
- **`apps/worker` (`ar-worker`)**: Background computational worker handling AR Text extrusion, SVG/raster AR Logo extrusion, AR Photo frames/reliefs, AR Portals, single-image Depth-SDF meshing, multi-image SfM/MVS photogrammetry, video keyframe reconstruction, 3D Gaussian Splatting training (`.spz` / `.ply`), QEM optimization, format conversion, and image analysis.
- **`apps/web` (`ar-web`)**: Leptos (CSR WebAssembly) dashboard, 3D creation studios, software-rasterized `ar_renderer::OrbitCamera` preview canvas, QR customizer, AR Experience editor, privacy analytics view, API key manager, and WebXR session launcher (`wasm32-unknown-unknown`).
- **`apps/cli` (`ar-cli`)**: Standalone command-line interface for DB migrations, SHA-256 model manifest verification, QR generation/decoding, mesh inspection/conversion/optimization, 3D text generation, image-to-3D reconstruction, SfM, and Gaussian Splat training.

### Library Crates (`crates/` — 25 modular crates)
| Layer | Crates |
|---|---|
| Core, Auth, Data & Queue | `ar-core`, `ar-auth`, `ar-database`, `ar-storage`, `ar-jobs`, `ar-analytics` |
| Geometry, Math & CV | `ar-math`, `ar-camera`, `ar-vision`, `ar-tracking`, `ar-slam` |
| Reconstruction & ML | `ar-sfm`, `ar-mvs`, `ar-reconstruction`, `ar-segmentation`, `ar-inference`, `ar-image-to-3d` |
| 3D Assets, Rendering & AR | `ar-mesh`, `ar-texture`, `ar-export`, `ar-gaussian-splat`, `ar-renderer`, `ar-webxr`, `ar-physics`, `ar-qrcode` |

### Supporting Directories
- **`shaders/`**: WGSL shaders (`pbr_mesh.wgsl`, `shadow_map.wgsl`, `gaussian_splat.wgsl`, `splat_preprocess.wgsl`).
- **`migrations/`**: SQL migrations (`migrations/postgres/`, `migrations/sqlite/`).
- **`models/`**: SafeTensors/ONNX/Burn model directories and JSON manifests (`depth/`, `segmentation/`, `feature-matching/`, `reconstruction/`, `face-tracking/`, `manifests/`).
- **`scripts/export_models.py`**: Optional offline Python ONNX/SafeTensors preparation helper (never required at application runtime).
- **`benchmarks/` & `tests/`**: Criterion performance suite (`ar-benchmarks`) and end-to-end API + worker integration suite (`ar-e2e-tests`).
- **`infrastructure/` & `docs/`**: Nginx reverse-proxy configuration, Docker/Docker Compose stack, CI workflow (`.github/workflows/ci.yml`), and 11 architectural/RE documents (`docs/*.md`).

---

## Feature Coverage & Verification Honesty

Detailed per-feature verification status (across all 26 capabilities) is maintained in [docs/FEATURE_PARITY.md](docs/FEATURE_PARITY.md) and served dynamically by `GET /api/v1/admin/features`.

Summary of observed implementation classes:
- **Verified End-to-End (Server / Worker / Unit / E2E)**: Authentication & RBAC, project management & sharing, multipart/resumable/magic-byte-validated uploads + SHA-256 dedup, AR Text / Logo / Photo / Portal creation, QEM & meshopt optimization, pure-Rust GLB/glTF/OBJ/STL/PLY/USDZ export & conversion, dynamic EC-H QR codes (`rqrr` verified), signed asset downloads, experience metadata / AR Data API, analytics telemetry & CSV/JSON export, and OpenAPI access.
- **Experimental / Baseline Algorithms**:
  - **Single-Image-to-3D**: Watertight `Depth-SDF + Naive Surface Nets + QEM -> GLB/USDZ` geometric baseline with optional ONNX Runtime depth/segmentation inference when external weights are provided in `models/`. No generative 3D diffusion/LRM weights are bundled.
  - **3D Gaussian Splatting**: Pure-Rust differentiable splat initialization, CPU Adam optimization, clone/split/prune densification, PLY/SPZ I/O, and WGSL shaders; no custom CUDA kernels bundled.
  - **AR Face Filters**: Rigid Umeyama/Kabsch 3D landmark fitting (`ar-tracking`) + optional ONNX session runner; external browser/ONNX facial landmark model weights required for live webcam landmark inference.
  - **Monocular Visual SLAM (`ar-slam`)**: Experimental SE(3) tracking & local bundle adjustment (init/reset unit-tested; recovers translation up to unknown monocular scale).
- **Partially Implemented / External Tool Adapters**: Multi-view photogrammetry (`ar-sfm` + `ar-mvs` + `ar-texture` unit-tested; optional external `colmap` and `ffmpeg` CLI adapters, while image sequences work natively without them), Leptos WASM dashboard & editor (compiles cleanly for `wasm32-unknown-unknown`, not driven in a headless browser test), and mobile browser AR video playback.

---

## Quick Start (Local Development)

### Prerequisites
- Rust stable toolchain (`rustc >= 1.100.1` with `rustfmt`, `clippy`, and `wasm32-unknown-unknown` target per [rust-toolchain.toml](rust-toolchain.toml))
- MSVC / C++ build tools on Windows or `build-essential` / `pkg-config` on Linux

### 1. Run the API Server with Embedded Worker (SQLite + Local Storage)
```powershell
Copy-Item .env.example .env
cargo run -p ar-cli -- migrate
cargo run -p ar-api
```
By default (see [.env.example](.env.example)), `ar-api` starts on `http://127.0.0.1:8080` using local SQLite (`ar_platform.db`), local content-addressed storage (`./data/storage`), an in-process priority broker (`AR_USE_INPROCESS_BROKER=true`), and an embedded worker (`AR_EMBEDDED_WORKER=true`).

- **OpenAPI Spec**: `http://127.0.0.1:8080/api/v1/openapi.json`
- **Interactive Docs**: `http://127.0.0.1:8080/docs`
- **Health & Metrics**: `http://127.0.0.1:8080/health`, `http://127.0.0.1:8080/ready`, `http://127.0.0.1:8080/metrics`

### 2. Separate Worker Mode (Production / PostgreSQL + Redis + MinIO)
```powershell
docker compose up --build
```
Or run `ar-worker` standalone once PostgreSQL, Redis, and MinIO are running with `AR_EMBEDDED_WORKER=false` and `AR_USE_INPROCESS_BROKER=false`:
```powershell
cargo run -p ar-worker
```

### 3. CLI Examples (`ar-cli`)
```powershell
# Generate & decode-verify an EC-H QR code
cargo run -p ar-cli -- qr generate https://example.com/ar/demo out.png --svg out.svg --ec H

# Extrude 3D text to GLB + USDZ
cargo run -p ar-cli -- text "HELLO AR" hello.glb --usdz hello.usdz

# Convert or simplify a mesh
cargo run -p ar-cli -- mesh optimize hello.glb optimized.glb --tris 4000
cargo run -p ar-cli -- mesh convert hello.glb hello.usdz

# Single-image baseline 3D reconstruction
cargo run -p ar-cli -- image-to-3d photo.png model.glb --usdz model.usdz

# Verify local AI model manifests (SHA-256 + pickle rejection)
cargo run -p ar-cli -- models verify
```

### 4. WebAssembly Frontend Build (`apps/web`)
```powershell
cargo check -p ar-web --target wasm32-unknown-unknown
# With Trunk installed, run inside apps/web (outputs to apps/web/dist/ for ar-api to serve):
# Push-Location apps\web; trunk build --release index.html; Pop-Location
```

---

## Testing & Benchmarks

Run the workspace unit + end-to-end integration tests and WASM frontend typecheck:
```powershell
cargo test --workspace --exclude ar-web
cargo check -p ar-web --target wasm32-unknown-unknown
cargo bench -p ar-benchmarks --bench ar_benchmarks -- --sample-size 20 --warm-up-time 1 --measurement-time 2
```

Measured Criterion results (`x86_64-pc-windows-msvc`, 16 logical CPUs, release bench profile) and full test details are documented in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

---

## Documentation Suite (`docs/`)
- [REVERSE_ENGINEERING.md](docs/REVERSE_ENGINEERING.md) — Clean-room web, network, and capability findings classified by evidence tier
- [FEATURE_PARITY.md](docs/FEATURE_PARITY.md) — Honest verification matrix across all 26 capabilities
- [ARCHITECTURE.md](docs/ARCHITECTURE.md) — Crate boundaries, async API/worker split, and data flow
- [ALGORITHMS.md](docs/ALGORITHMS.md) — Mathematical derivations for ORB, PnP, SfM/BA, QEM, USDZ, and 3DGS
- [MODEL_ARCHITECTURE.md](docs/MODEL_ARCHITECTURE.md) & [MODEL_CARD.md](docs/MODEL_CARD.md) — ONNX/Burn/Candle adapters, safetensors policy, limitations
- [DATABASE.md](docs/DATABASE.md) — Schema design, dual SQLite/PostgreSQL migrations, retention policies
- [API.md](docs/API.md) — Endpoints, authentication, resumable uploads, SSE events, AR Data API
- [SECURITY.md](docs/SECURITY.md) — Argon2id, JWT rotation, HMAC signed URLs, magic-byte/ZIP guards, pickle rejection
- [BENCHMARKS.md](docs/BENCHMARKS.md) — Host baseline & measured Criterion timings
- [DEPENDENCIES.md](docs/DEPENDENCIES.md) — Verified crate stack and licenses

## License
Dual-licensed per [Cargo.toml](Cargo.toml): `MIT OR Apache-2.0`.
