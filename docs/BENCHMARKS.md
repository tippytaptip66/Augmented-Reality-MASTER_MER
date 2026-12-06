# Benchmarks & Performance Validation (`BENCHMARKS.md`)

## 1. Host Environment Baseline

Observed directly on the development and test machine:
- **OS**: Windows (`x86_64-pc-windows-msvc`)
- **Toolchain**: `rustc 1.100.0` / `cargo 1.100.0` (`rust-toolchain.toml`, with `wasm32-unknown-unknown` target installed)
- **CPU**: 16 logical processors
- **GPU**: Integrated `AMD Radeon(TM) Graphics` (no discrete NVIDIA CUDA GPU on host; `wgpu` headless adapter test passes on host)
- **Local Test Runtime**: SQLite (`SQLx`) + `LocalFsStorage` + in-process `JobBroker` (`ar-worker`). Docker, PostgreSQL, Redis, MinIO, FFmpeg, and COLMAP are externally orchestrated via `docker-compose.yml` and not running natively on the Windows host.

---

## 2. Criterion Benchmark Suite (`benchmarks/benches/ar_benchmarks.rs`)

Five end-to-end computational benchmarks execute real platform code paths (not synthetic sleeps):

1. **`qr_generate_and_decode_png`**: EC-H QR code PNG synthesis (`420px`) + `rqrr` full decode verification (`ar-qrcode`).
2. **`ar_text_mesh_and_glb_usdz`**: `"AR CODE"` 3D outline triangulation, extrusion, and simultaneous GLB + pure-Rust USDZ packaging (`ar-mesh` + `ar-export`).
3. **`mesh_qem_simplify_50pct`**: Quadric Error Metric (QEM) mesh decimation reducing `"BENCHMARK 3D"` mesh triangles by ~50% (`ar-mesh`).
4. **`vision_extract_orb_320x240`**: FAST-9 keypoint extraction, Harris scoring, orientation, and rotated BRIEF (256-bit ORB) descriptors on `320x240` image (`ar-vision`).
5. **`gaussian_splat_1iter_64x48`**: 64-splat projection, alpha-blended `64x48` differentiable rasterization, L1+MSE loss backpropagation, and Adam step (`ar-gaussian-splat`).

---

## 3. Measured Criterion Benchmark Results

Command executed:

```powershell
cargo bench -p ar-benchmarks --bench ar_benchmarks -- --sample-size 20 --warm-up-time 1 --measurement-time 2
```

> All rows below report exact `[low median high]` Criterion measurements captured directly from the tool output on release (`--profile bench`) optimization (`target(s) in 20.40s`):

| Benchmark | Configuration | Low | Median | High | Throughput / Notes |
|---|---|---|---|---|---|
| `qr_generate_and_decode_png` | 20 samples, 210 iters | `12.003 ms` | **`12.081 ms`** | `12.171 ms` | Full EC-H raster render + `rqrr` verification (~82.8 ops/s) |
| `ar_text_mesh_and_glb_usdz` | 20 samples, 420 iters | `5.3700 ms` | **`5.4279 ms`** | `5.5061 ms` | End-to-end text geometry + binary GLB + uncompressed USDZ (~184 ops/s) |
| `mesh_qem_simplify_50pct` | 20 samples, 630 iters | `3.3866 ms` | **`3.4620 ms`** | `3.5388 ms` | QEM edge-collapse decimation (~289 ops/s) |
| `vision_extract_orb_320x240` | 20 samples, 420 iters | `5.3729 ms` | **`5.4220 ms`** | `5.4960 ms` | Up to 500 ORB keypoints + descriptors (~184 fps CPU) |
| `gaussian_splat_1iter_64x48` | 20 samples, 5670 iters | `348.89 µs` | **`351.98 µs`** | `355.79 µs` | Single forward/backward Adam training step (~2,841 steps/s on CPU) |
| NVIDIA CUDA / TensorRT Inference | Discrete NVIDIA GPU | — | — | — | *Blocked by hardware on Windows host (no discrete CUDA GPU)* |
