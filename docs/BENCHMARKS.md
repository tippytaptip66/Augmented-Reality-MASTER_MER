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

> All rows below report exact `[low median high]` Criterion measurements captured directly from the tool output on release (`--profile bench`) optimization (`target(s) in 4.64s`):

| Benchmark | Configuration | Low | Median | High | Throughput / Notes |
|---|---|---|---|---|---|
| `qr_generate_and_decode_png` | 20 samples, 210 iters | `12.982 ms` | **`13.069 ms`** | `13.176 ms` | Full EC-H raster render + `rqrr` verification (~76.5 ops/s) |
| `ar_text_mesh_and_glb_usdz` | 20 samples, 420 iters | `5.2307 ms` | **`5.5880 ms`** | `5.8672 ms` | End-to-end text geometry + binary GLB + uncompressed USDZ (~179 ops/s) |
| `mesh_qem_simplify_50pct` | 20 samples, 630 iters | `4.1596 ms` | **`4.2249 ms`** | `4.2928 ms` | QEM edge-collapse decimation (~237 ops/s) |
| `vision_extract_orb_320x240` | 20 samples, 420 iters | `5.6072 ms` | **`5.6612 ms`** | `5.7249 ms` | Up to 500 ORB keypoints + descriptors (~177 fps CPU) |
| `gaussian_splat_1iter_64x48` | 20 samples, 5880 iters | `342.58 µs` | **`345.51 µs`** | `348.56 µs` | Single forward/backward Adam training step (~2,894 steps/s on CPU) |
| NVIDIA CUDA / TensorRT Inference | Discrete NVIDIA GPU | — | — | — | *Blocked by hardware on Windows host (no discrete CUDA GPU)* |
