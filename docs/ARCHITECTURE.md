# System Architecture (`ar-platform`)

## 1. Architectural Style

`ar-platform` follows a **Rust-first Modular Monolith + Dedicated Computational Worker** architecture:

- **`apps/api` (`ar-api`)**: High-concurrency asynchronous HTTP/WebSocket/SSE server built on **Axum 0.8**, **Tokio 1.54**, **Tower**, and **Utoipa 6.0**. Handles authentication, RBAC, upload streaming, experience publishing, QR resolution (`/ar/{id}`), analytics ingestion, and job dispatch. **Never runs heavy CPU/GPU reconstruction inside HTTP request handlers.**
- **`apps/worker` (`ar-worker`)**: Isolated computational worker process consuming prioritized jobs from a bounded queue (Redis + PostgreSQL in cluster deployments; persistent DB-backed queue in standalone single-node deployments). Executes CV, SfM/MVS, AI inference, Gaussian Splatting training, mesh decimation, and USDZ/GLB conversion on Rayon thread pools and `wgpu` compute queues.
- **`apps/web` (`ar-web`)**: Reactive **Leptos 0.8** WebAssembly SPA compiled to `wasm32-unknown-unknown`, embedding the `ar-renderer` (`wgpu` + WGSL) 3D/Splat canvas and `ar-webxr` AR session controller.
- **`apps/cli` (`ar-cli`)**: Operations, database migration, model manifest verification, offline pipeline execution, and benchmarking CLI.

---

## 2. High-Level Architecture Diagram

```mermaid
flowchart LR
    Client["Browser / Mobile (Leptos WASM + wgpu + WebXR / Quick Look / Scene Viewer)"]
    Nginx["Nginx Reverse Proxy (TLS, Rate Limit, Static Cache)"]
    API["apps/api (Axum + Tokio + Tower + Utoipa)"]
    PG[("PostgreSQL (SQLx)")]
    Redis[("Redis (Priority Queue + PubSub + Rate Limits)")]
    MinIO[("MinIO / S3 Object Storage")]
    Worker["apps/worker (Rayon + wgpu Compute + Burn / Candle / ort)"]
    Ext["Controlled Adapters (FFmpeg / COLMAP / Optional External LLM)"]

    Client --> Nginx --> API
    API --> PG
    API --> Redis
    API --> MinIO
    Redis --> Worker
    PG --> Worker
    MinIO --> Worker
    Worker --> Ext
    Worker -->|"SSE / WS Progress"| Redis
```

---

## 3. Crate Dependency Graph (25 Workspace Crates)

To prevent circular dependencies and keep compilation fast, crates are organized into strict layers:

1. **Layer 0 (Core & Math)**:
   - `ar-core`: Domain models, error types (`thiserror`), RBAC permissions, config, SHA-256 helpers.
   - `ar-math`: `glam` (0.33) + `nalgebra` (0.35), SE(3)/SO(3), SVD, LM/GN nonlinear least-squares, Adam, finite differences.
2. **Layer 1 (Persistence, Security & Infra)**:
   - `ar-auth`: Argon2id, JWT, refresh rotation, CSRF, API keys, Axum extractors/middleware.
   - `ar-database`: SQLx (0.9) repositories, migrations, ownership filters, transaction helpers.
   - `ar-storage`: `ObjectStorage` trait (`S3`/`MinIO` + local CAS), magic-byte validation, ZIP safety, HMAC signed URLs.
   - `ar-jobs`: Bounded priority job queue, retries, cancellation tokens, idempotency, worker recovery, event bus.
   - `ar-analytics`: Scan event ingestion, UA parsing, IP hashing, retargeting config, rollups.
   - `ar-qrcode`: `qrcode` + `rqrr` round-trip verified QR generation (PNG/SVG).
3. **Layer 2 (Geometry, Vision, Camera & Physics)**:
   - `ar-camera`: Intrinsics, Brown-Conrady distortion, Zhang/DLT calibration, epipolar geometry, triangulation.
   - `ar-vision`: `kornia-image`/`kornia-imgproc` + native Rust Gaussian/Canny/FAST/BRIEF/ORB/SIFT, RANSAC, PnP, Lucas-Kanade optical flow, blur metrics.
   - `ar-mesh`: GLTF/OBJ/STL/PLY/X3D loaders, QEM decimation (`meshopt` + native QEM), normals/tangents, hole detection/repair, LODs.
   - `ar-texture`: UV atlas mapping, multi-view texture baking, normal/roughness generation, mipmaps.
   - `ar-export`: GLB, glTF, OBJ, STL, PLY, pure-Rust USDZ packager, material reporting.
   - `ar-physics`: `rapier3d` (0.36) colliders, raycasts, surface drop simulation.
4. **Layer 3 (AI Inference & 3D Reconstruction)**:
   - `ar-inference`: SHA-256 verified model registry, `ort` / `burn` / `candle` runtimes, model traits.
   - `ar-segmentation`: Background removal, U2-Net/MobileSAM/saliency segmentation, alpha matting, monocular depth normalization.
   - `ar-image-to-3d`: Single-image-to-3D pipeline (TripoSR/SF3D model driver + depth-to-SDF Marching Cubes geometric baseline -> GLB).
   - `ar-sfm`: Incremental/Global SfM, bundle adjustment, degeneracy checks, optional `ColmapAdapter`.
   - `ar-mvs`: PatchMatch stereo, depth fusion, outlier filtering, Screened Poisson / voxel SDF meshing.
   - `ar-gaussian-splat`: 3DGS training (Adam, densification, pruning, L1+SSIM) + PLY/SPZ serialization.
   - `ar-reconstruction`: Video frame extraction (`ffmpeg` adapter), keyframe selection, end-to-end SfM/MVS/3DGS orchestration.
5. **Layer 4 (Tracking, Rendering & WebXR)**:
   - `ar-tracking`: Spatial anchors, RANSAC plane fitting, surface placement, face landmark rigid pose fitting.
   - `ar-slam`: Experimental monocular Visual SLAM (VO, local BA, loop closure, pose graph, EKF).
   - `ar-renderer`: `wgpu` (30.0) + WGSL PBR mesh & Gaussian Splat renderer (native + `wasm32` WebGPU/WebGL2).
   - `ar-webxr`: WebXR `immersive-ar` (`hit-test`, `dom-overlay`, `light-estimation`), Quick Look & Scene Viewer routing.

---

## 4. End-to-End Request & Processing Flow

```mermaid
sequenceDiagram
    participant U as User / Browser
    participant A as ar-api (Axum)
    participant S as ar-storage (MinIO/CAS)
    participant D as ar-database (Postgres)
    participant Q as ar-jobs (Redis/DB)
    participant W as ar-worker

    U->>A: POST /api/v1/assets/upload (multipart / chunked)
    A->>A: Validate magic bytes, size limit, auth
    A->>S: Stream & SHA-256 deduplicate
    A->>D: Insert assets + asset_versions (owner_id)
    U->>A: POST /api/v1/generate/image-to-3d (Idempotency-Key)
    A->>D: Create generation_jobs (queued)
    A->>Q: Enqueue priority job
    A-->>U: 202 Accepted { job_id }
    U->>A: GET /api/v1/jobs/{id}/events (SSE / WS)
    W->>Q: Pop job
    W->>S: Read source asset
    W->>W: Run segmentation -> depth/3D inference -> mesh/QEM -> GLB/USDZ
    W->>S: Store output GLB/USDZ
    W->>D: Update job succeeded + output asset
    W-->>A: Publish progress event
    A-->>U: SSE progress=100%, output_asset_id
    U->>A: POST /api/v1/experiences/{id}/publish
    U->>A: POST /api/v1/qrcodes
    A-->>U: SVG/PNG QR pointing to /ar/{experience_id}
```
