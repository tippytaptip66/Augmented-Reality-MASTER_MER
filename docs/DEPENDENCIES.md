# Dependency Verification & Compatibility Matrix (`DEPENDENCIES.md`)

Every crate below was queried directly against `crates.io` (`cargo info`) on 2026-12-06 to verify exact version availability, license compatibility, MSRV (`rustc 1.100.0`), and transitive version unification across the workspace.

## 1. Transitive Unification Decisions
1. **`wgpu` pinned to `30.0.2` (not `31.0.1`)**: Both `bevy 0.20.1` (`bevy_render 0.20.1`), `burn 0.22.1` (`cubecl-wgpu 0.11.4`), and `wgpu-3dgs-viewer 0.8.0` depend on `wgpu 30.x`. Pinning `30.0.2` ensures a single unified `wgpu` version across native, WASM, Bevy, Burn, and 3DGS!
2. **`glam` pinned to `0.33.12`**: Matches `bevy_math 0.20.1` (`0.33.2`) and `wgpu-3dgs-viewer 0.8.0` (`0.33`).
3. **`nalgebra` pinned to `0.35.0`**: Matches `rapier3d 0.36.1` (`0.35`) and `kornia-3d 0.2.0` (`0.35`).
4. **`kornia-image / kornia-imgproc / kornia-io / kornia-3d` pinned to `0.2.0` (Apache-2.0)**: Avoids legacy `kornia-rs 0.1.5` (`license: unknown`) and `kornia-pnp 0.1.10` (which pulls older `nalgebra 0.32`). PnP/ICP are implemented cleanly on `nalgebra 0.35.0` in `ar-vision` / `ar-tracking`.
5. **Stable tracks over pre-release**: `leptos = "0.8.23"`, `burn = "0.22.1"`, `redis = "1.8.3"` selected instead of `0.9.0-rc2` / `0.23.0-pre.3` / `2.0.0-rc.4`.
6. **`ort = "2.0.0-rc.15"` with `load-dynamic`**: Prevents mandatory link-time binary downloads when compiling in offline/CI environments while enabling hardware-accelerated ONNX Runtime at runtime when `onnxruntime` dynamic library is present.

---

## 2. Verified Crate Inventory

| Category | Crate | Pinned Version | License | MSRV | Role |
|---|---|---|---|---|---|
| **Backend Web** | `axum` | `0.8.9` | MIT | 1.80 | REST API, multipart, SSE, WebSockets |
| | `tokio` | `1.54.1` | MIT | — | Async runtime |
| | `tower` / `tower-http` | `0.5.3` / `0.7.1` | MIT | — | Middleware, CORS, tracing, limits |
| | `utoipa` / `utoipa-axum` / `utoipa-swagger-ui` | `6.0.0` / `0.3.0` / `10.0.2` | MIT OR Apache-2.0 | 1.88 | OpenAPI 3.1 + Swagger UI |
| | `serde` / `serde_json` | `1.0.229` | MIT OR Apache-2.0 | — | Serialization |
| **Database & Queue** | `sqlx` | `0.9.1` | MIT OR Apache-2.0 | 1.94 | PostgreSQL + SQLite dev/test pool |
| | `redis` | `1.8.3` | BSD-3-Clause | 1.80 | Job broker, pub/sub, rate limiting |
| | `object_store` / `rust-s3` | `0.14.2` / `0.39.0` | MIT/Apache-2.0 | — | MinIO/S3 object storage adapter |
| **Security & Auth** | `argon2` | `0.6.0` | MIT OR Apache-2.0 | — | Argon2id password hashing |
| | `jsonwebtoken` | `12.0.0` | MIT | — | JWT signing/verification |
| | `sha2` / `hmac` | `0.11.3` / `0.13` | MIT OR Apache-2.0 | — | Content addressing, HMAC signed URLs |
| **Frontend WASM** | `leptos` | `0.8.23` | MIT | 1.88 | Reactive WASM web UI |
| | `wasm-bindgen` / `web-sys` / `gloo` | `0.2.130` / `0.3.107` / `0.13.0` | MIT OR Apache-2.0 | — | Browser DOM, WebXR, Canvas, Fetch |
| **Graphics & 3D** | `wgpu` | `30.0.2` | MIT OR Apache-2.0 | 1.87 | Native + WebGPU/WebGL2 rendering & compute |
| | `wgpu-3dgs-viewer` / `spz` | `0.8.0` / `0.0.6` | MIT OR Apache-2.0 | — | 3DGS viewer & Niantic SPZ codec |
| | `bevy` (optional feature) | `0.20.1` | MIT OR Apache-2.0 | 1.97 | Native desktop 3D scene module |
| | `glam` / `nalgebra` | `0.33.12` / `0.35.0` | MIT/Apache-2.0 | 1.85/1.89 | 3D & scientific linear algebra |
| | `rapier3d` | `0.36.1` | Apache-2.0 | 1.86 | Rigid-body physics & raycasting |
| **Geometry & Formats** | `gltf` / `tobj` / `stl_io` / `ply-rs` | `1.4.1` / `4.0.5` / `0.11.1` / `0.1.3` | MIT/Apache-2.0 | — | 3D mesh import/export |
| | `meshopt` / `marching-cubes` | `0.7.0` / `0.1.2` | MIT/Apache-2.0 | 1.87 | Mesh optimization & isosurface extraction |
| | `ttf-parser` / `lyon` / `earcutr` / `usvg` / `resvg` | `0.25.1` / `1.0.19` / `0.5.0` / `0.50.0` | MIT/Apache-2.0/MPL-2.0 | — | Font & SVG vectorization -> 3D extrusion |
| **AI & Vision** | `burn` | `0.22.1` | MIT OR Apache-2.0 | 1.95 | Rust ML training & inference (`ndarray`+`wgpu`) |
| | `candle-core` / `candle-nn` / `candle-transformers` | `0.11.1` | MIT OR Apache-2.0 | — | Safetensors ML inference |
| | `ort` | `2.0.0-rc.15` | MIT OR Apache-2.0 | 1.92 | ONNX Runtime (`load-dynamic`) |
| | `safetensors` / `ndarray` | `0.8.0` / `0.17.2` | Apache-2.0/MIT | — | Weights & tensors |
| | `kornia-image` / `kornia-imgproc` / `kornia-3d` / `kornia-io` | `0.2.0` | Apache-2.0 | 1.89 | Native Rust CV types & processing |
| | `image` / `rayon` | `0.25.10` / `1.12.0` | MIT OR Apache-2.0 | — | Image decoding & CPU parallelism |
| **QR & Quality** | `qrcode` / `rqrr` | `0.15.0` / `0.11.0` | MIT/Apache-2.0/ISC | 1.85 | QR encoding & decoding verification |
| | `thiserror` / `anyhow` / `tracing` / `proptest` / `criterion` | `2.0.21` / `1.0.105` / `0.1.44` / `1.12.0` / `0.8.2` | MIT OR Apache-2.0 | — | Errors, logging, property tests, benchmarks |

## 3. Optional External Native Adapters (Explicitly Separated)
- **`ffmpeg` / `ffprobe` (LGPL/GPL depending on build)**: Optional CLI adapter in `ar-reconstruction` for arbitrary `.mp4`/`.mov` frame extraction; pure-Rust frame-sequence/image-folder ingestion works without `ffmpeg`.
- **`colmap` (BSD)**: Optional `ColmapAdapter` in `ar-sfm` invoked via sandboxed subprocess when dense external photogrammetry is explicitly requested alongside our native Rust SfM/MVS pipeline.
- **`onnxruntime` shared library**: Optional runtime DLL/`.so` loaded dynamically by `ort` when installed.
- **No GPL source in Rust tree**: Zero GPL/AGPL crates are linked; clean-room Rust CV/SLAM algorithms are original Apache-2.0/MIT implementations.
