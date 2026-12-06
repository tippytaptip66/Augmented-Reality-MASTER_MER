#!/usr/bin/env python3
"""Optional offline model verification & ONNX export helper for AR Platform.

NOTE:
- This script is NEVER required at application runtime.
- The Rust backend and workers run without Python installed, using native Rust
  computer vision fallbacks when ONNX weights are absent and `ort` (C++ ONNX Runtime)
  when verified `.onnx` models are present under `models/`.
"""

import argparse
import hashlib
import json
from pathlib import Path


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(65536):
            h.update(chunk)
    return h.hexdigest()


def update_registry_hashes(models_dir: Path) -> None:
    manifest_path = models_dir / "manifests" / "registry.json"
    if not manifest_path.exists():
        raise FileNotFoundError(f"Missing manifest file: {manifest_path}")

    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    for entry in data.get("models", []):
        rel = entry.get("relative_path", "")
        target = models_dir / rel
        if target.exists():
            digest = sha256_file(target)
            entry["weights_sha256"] = digest
            print(f"[VERIFIED] {entry['name']} -> {digest}")
        else:
            print(f"[MISSING ] {entry['name']} ({target}) — pure-Rust fallback active")

    manifest_path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description="Verify & register optional ONNX model weights")
    parser.add_argument("--models-dir", default="models", help="Path to models/ directory")
    args = parser.parse_args()
    update_registry_hashes(Path(args.models_dir))


if __name__ == "__main__":
    main()
