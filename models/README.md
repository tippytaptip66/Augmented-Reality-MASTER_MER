# Model Weights Installation Guide

Per `SECURITY.md` and `MODEL_CARD.md`, this platform **never** downloads unverified model weights automatically at startup and rejects pickle/arbitrary executable weights (`.pkl`, `.pt`, `.pth`).

## Supported Directories
- `models/segmentation/` — `u2netp.onnx` (Apache-2.0) or `mobilesam_encoder.onnx` + `mobilesam_decoder.onnx`
- `models/depth/` — `depth_anything_v2_vits.safetensors` (Apache-2.0) or `.onnx`
- `models/feature-matching/` — optional learned descriptor ONNX models
- `models/reconstruction/` — `triposr.onnx` (MIT)
- `models/face-tracking/` — `face_landmark.onnx` (Apache-2.0)

## Verification Workflow
1. Place exported `.onnx` or `.safetensors` weights into the appropriate directory above (see `scripts/export_models.py` for offline PyTorch -> ONNX conversion instructions).
2. Compute SHA-256 checksums (`sha256sum` / PowerShell `Get-FileHash -Algorithm SHA256`) and update `weights_sha256` inside `models/manifests/registry.json`.
3. Verify manifests before starting `ar-worker`:
   ```bash
   cargo run -p ar-cli -- models verify --manifest models/manifests/registry.json
   ```
4. When optional weights are absent, `ar-segmentation`, `ar-image-to-3d`, and `ar-tracking` run pure-Rust baseline computer vision pipelines (salient foreground extraction, gradient/photometric depth-to-TSDF Marching Cubes, and classical FAST/ORB/LK tracking) and explicitly report `runtime_mode: "rust_baseline"` in job diagnostics.
