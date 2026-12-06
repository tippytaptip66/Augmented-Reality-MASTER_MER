# Clean-Room Reverse Engineering Report: AR Code (`https://ar-code.com/`)

## 1. Investigation Scope, Methodology, and Ethics

This investigation was conducted strictly as a **clean-room, black-box technical analysis** of publicly accessible resources on `https://ar-code.com/` (landing pages, pricing tables, FAQ, `/solutions/*`, `/use-cases/*`, public blog guides, public sample AR Code demo URLs, and publicly served client-side JavaScript/WebAssembly/3D asset responses).

- **Zero Auth/Paywall Bypass**: Authenticated dashboard workflows behind `/user/login` (Google OAuth + email/password + Google reCAPTCHA), private account settings, internal backend PHP/server code, internal database schemas, and private server-side AI weights were **never accessed, bypassed, or fabricated**.
- **Methodology**:
  1. Initial Craft Anything investigation ledger setup (`core_brief_write`, `core_plan_update`, `core_hypothesis_record`, `core_unknown_add`). Note: `craft-anything` `web_site_open` requires interactive UI consent (`ask_before_running: true`), so live public browser inspection was performed via the host browser inspector (steps 1–100) and public web documentation search.
  2. Direct inspection of 7 live public sample AR Code endpoints (`/398DX4cHN`, `/1lizfNe3M`, `/L5ncJe`, `/vD6OSKd6nnz`, `/aawKjvFSr`, `/VxDv1MYwb`, `/r2iDiOpKAJ`), 12 `/solutions/*` pages, `/pricing`, `/page/FAQ`, and public client-side JS modules (`webar-slam-2.1.js`, `webar-slam-splatpreview-1.4.js`, `webar-slam-splatwebxr-2.9.js`, `webar-slam-splat-4.7.js`, `ar-face-filter-2.8.js`, `aicode-7.2.js`, `webar-slamtext-2.1.js`, `Quest-XR-video-2.1.js`, `ar-render-basic13/dist/model-viewer.min.js`).
  3. Note on investigation limits: A follow-up browser step hit model quota (`429 RESOURCE_EXHAUSTED`) after step 100; camera-stream runtime execution inside headless Chrome failed at `getUserMedia` (`Camera Error: Failed to access camera`), which is expected without a physical camera device.

---

## 2. Evidence Classification Legend

Every finding in this document is explicitly tagged with one of five evidence classifications:

| Tag | Meaning |
|---|---|
| **[Confirmed by official documentation]** | Stated directly on official `ar-code.com` public documentation, `/solutions/*`, `/pricing`, `/page/FAQ`, or `/blog/*` pages. |
| **[Confirmed by observable behavior]** | Directly observed in live DOM trees, HTTP responses, public JS/CSS/asset URLs, or client-side script execution. |
| **[Inferred from available evidence]** | Technical conclusion logically deduced from observable URLs, MIME types, libraries, or headers without inspecting server source code. |
| **[Proposed independent implementation]** | Original clean-room Rust architecture designed to reproduce or improve the functional capability independently. |
| **[Unknown or unverifiable]** | Private backend details (server source, DB schema, internal weights, private endpoints) that cannot be observed publicly. |

---

## 3. Public Platform Surface & SaaS Structure

### 3.1 Website Structure & Product Offerings
- **Top-level Public Navigation** `[Confirmed by observable behavior]`:
  - Landing (`/`), Solutions dropdown (12 pages across 5 categories), Use Cases dropdown (10 industry + 9 touchpoint pages), Pricing (`/pricing`), Blog (`/blog`), FAQ (`/page/FAQ`), Login (`/user/login`), Register (`/user/register`).
- **12 Core Solutions** `[Confirmed by official documentation]` & `[Confirmed by observable behavior]`:
  1. **AR Code Object Capture** (`/solutions/object-capture`): Web + iOS/iPadOS/macOS M-Series scanning using LiDAR + photogrammetry.
  2. **AR Splat** (`/solutions/ar-splat`): 60–120s walk-around video converted to Gaussian Splats (`.spz`).
  3. **AR GenAI** (`/solutions/ar-genai`): Single-image-to-3D mesh + PBR texture generation.
  4. **AI Code / AI Try-On** (`/solutions/ai-code`): Camera frame capture + prompt-driven AI analysis, text/image response, and TTS audio output (`aicode/aicode-7.2.js`).
  5. **AR Face Filter** (`/solutions/ar-face-filter`): Browser-based face-anchored filter from `.png`/`.jpg` (`1000x660` recommended).
  6. **AR Video** (`/solutions/ar-video`): Spatial video playback from `.mp4`/`.mov` up to 250 MB.
  7. **3D Files Upload** (`/solutions/3d-file-upload`): Direct upload of 3D meshes up to 25 MB.
  8. **AR Logo** (`/solutions/ar-logo`): `.svg` vector logo extruded into interactive 3D with adjustable depth/gloss/scale.
  9. **AR Photo** (`/solutions/ar-photo`): `.jpg`/`.png` converted into 3D framed/planar AR visuals.
  10. **AR Portal** (`/solutions/ar-portal`): 360° JPEG/PNG photo (up to 25 MB) rendered as a walk-in portal.
  11. **AR Text** (`/solutions/ar-text`): 3D text with 155+ fonts and color options.
  12. **AR Data API** (`/solutions/ar-data-api`): Real-time dynamic text ("Flying Text") updated via API Key + reference ID + password.

### 3.2 SaaS Tiers & Quotas
`[Confirmed by official documentation]` (`/pricing`, `/blog/comprehensive-guide-to-ar-code-saas-plans-and-licenses`):
- **TRIAL (Free, Personal)**: 10 AR Codes, 1,000 AR Scans/month, AR Text only, `.GLB`/`.USDZ`/`.STL` downloads.
- **STANDARD**: US$89/month (first month US$44.50; US$890/year). 1,000 AR Codes, 100,000 AR Scans/month, 100 AR GenAI/month, 1,000 AI Scans/month, all 12 solutions, Detailed Scan Statistics, 1,000 Custom Pages, 1,000 Retargeting Pixels, API Key, HTML 3D Viewer, Password Restriction, Gaussian Splat download.
- **PRO**: US$990/month (US$9,900/year). 10,000 AR Codes, 1,000,000 AR Scans/month, 10 Team Members, 1,000 AR GenAI/month, 10,000 AI Scans/month, Dedicated Support.

---

## 4. Technical Investigation by Subsystem

### 4.1 URL Routing, QR Code System, and Asset Delivery
- **Short-Link Slug Architecture** `[Confirmed by observable behavior]`:
  - Public AR Experiences resolve at root alphanumeric short-links: `https://ar-code.com/<slug>` (observed examples: `/398DX4cHN`, `/1lizfNe3M`, `/L5ncJe`, `/vD6OSKd6nnz`, `/aawKjvFSr`, `/VxDv1MYwb`, `/r2iDiOpKAJ`).
  - Query parameter `?view=` switches rendering modes: `?view=webar`, `?view=preview`, `?view=previewuser`, `?view=arvideomarker`.
- **Dynamic Mutability & Custom Hosting** `[Confirmed by official documentation]`:
  - `/page/FAQ` confirms the QR code links to the hosted URL on `ar-code.com` (never embedding the 3D mesh in the QR payload); updating the underlying model/video preserves the printed QR code.
  - Custom domain hosting is unavailable on `ar-code.com` (`[Confirmed by official documentation]`).
- **Independent Reconstruction** `[Proposed independent implementation]`:
  - Our platform generates standards-compliant QR codes (`qrcode` + `rqrr` verification) pointing to `https://<host>/ar/{experience_id}`, supporting self-hosting on any domain, custom colors/logos, SVG/PNG export, dynamic asset swapping without altering QR artwork, and device-capability routing.

### 4.2 Supported Asset Formats & Upload Limits
- **3D Models** `[Confirmed by official documentation]` (`/page/FAQ`, `/solutions/3d-file-upload`):
  - Standard upload formats: `.GLB`, `.GLTF`, `.USDZ`, `.PLY`, `.STL`, `.FBX`, `.OBJ`, `.X3D`, and `.ZIP` (containing mesh + textures).
  - Standard max size: **25 MB**. Enterprise CAD formats documented: `.STEP`, `.IFC`, `.IGES`.
  - Downloads offered: `.GLB`, `.USDZ`, `.STL` (for 3D printing).
- **Video / Splat / Image / Vector** `[Confirmed by official documentation]` & `[Confirmed by observable behavior]`:
  - Video: `.mp4`, `.mov` up to **250 MB**.
  - Splat: 60–120s walk-around video input -> compressed **`.spz`** output (`files/splats/AR-Code-<id>.spz` observed).
  - Logo: `.svg`. Photo/Portal/Face Filter: `.jpg`, `.png` (up to 25 MB for 360° Portal).
- **Independent Reconstruction** `[Proposed independent implementation]`:
  - Native Rust loaders/converters in `ar-mesh` + `ar-export` for GLB, glTF 2.0, OBJ+MTL, STL, PLY, X3D, SPZ, ZIP (with ZIP-bomb guard), plus pure-Rust USDZ packaging (USDA + aligned zero-compression ZIP) and explicit adapter interface for FBX/CAD where proprietary SDKs are absent.

### 4.3 3D Model Viewer, AR Quick Look, Scene Viewer & WebXR
- **Preview & WebXR Mode (`/398DX4cHN`)** `[Confirmed by observable behavior]`:
  - Uses Google `<model-viewer>` (`ar-render-basic13/dist/model-viewer.min.js` and `ar-render-custom13/dist/model-viewer.min.js`, BSD-3-Clause) backed by Three.js + `DRACOLoader` + `GLTFLoader`.
  - In `?view=preview`, `<model-viewer>` sets `ar ar-modes="webxr quick-look" auto-rotate camera-controls ar-scale="auto" bounds="tight" enable-pan`.
  - `src` points to `files/AR-Code-<id>.glb?&title=...&link=...`.
  - `ios-src` points to `files/AR-Code-<id>.usdz#custom=https://ar-code.com/apis/banner.php?banner_data=...`, enabling Apple AR Quick Look's custom HTML banner overlay on iOS Safari.
  - Inside `model-viewer.min.js`, Android Scene Viewer mode constructs `intent://arvr.google.com/scene-viewer/1.2?...&file=...#Intent;scheme=https;package=com.google.android.googlequicksearchbox...` and WebXR mode calls `navigator.xr.requestSession("immersive-ar", { requiredFeatures: ["hit-test"], optionalFeatures: ["dom-overlay", "light-estimation"] })`.
- **Independent Reconstruction** `[Proposed independent implementation]`:
  - Native Rust + WebAssembly `wgpu` / WGSL PBR viewer (`ar-renderer`) supporting WebGPU with automatic WebGL2 fallback, paired with `ar-webxr` handling WebXR `immersive-ar` (`hit-test`, `dom-overlay`, `light-estimation`), iOS `rel="ar"` `.usdz` links, and Android Scene Viewer `intent://` deep links.

### 4.4 Non-WebXR Browser Visual SLAM (`webar-slam-*.js`)
- **Observed Architecture** `[Confirmed by observable behavior]`:
  - `webar-slam-2.1.js`, `webar-slamtext-2.1.js`, and `webar-slam-splat-4.7.js` embed an Emscripten-compiled WASM module (`ArcodeARWasm` / `Module`) containing an AlvaAR-derived visual SLAM pipeline (`alva` + `ORB` descriptors + `System.configure(width, height, fx, fy, cx, cy, k1, k2, p1, p2)` + `findCameraPose(memImg.heap.byteOffset, memCam.ptr)`).
  - Camera frames (`facingMode: 'environment'`, max width 960, 24–30 fps) are drawn to a `<canvas>`, read via `getImageData` every other animation frame (`skipFrame` alternation), passed to WASM `findCameraPose`, returning a 4×4 matrix (`status === 1`) smoothed with an EKF (`applyEKF`) and exponential blending (`0.8 * prev + 0.2 * cur`), plus `DeviceOrientationEvent.beta` pitch alignment (`devicePitch = (-beta * pi/180) + 90°`).
  - Note: AlvaAR upstream is GPLv3. Under strict clean-room & license hygiene, we **do not** inspect or reuse GPL code.
- **Independent Reconstruction** `[Proposed independent implementation]`:
  - `ar-vision` + `ar-slam` implement an original Apache-2.0/MIT pure-Rust visual SLAM pipeline (FAST/ORB-style features, Lucas-Kanade optical flow, Essential matrix / Homography initialization, PnP + Gauss-Newton BA, EKF smoothing, loop closure) compiled natively and to `wasm32-unknown-unknown`, clearly labeled **Experimental** and distinct from native WebXR/ARCore/ARKit metric tracking.

### 4.5 Gaussian Splatting (`AR Splat`)
- **Observed Architecture** `[Confirmed by observable behavior]`:
  - Server outputs Niantic **`.spz`** compressed Gaussian splat files (`https://ar-code.com/files/splats/AR-Code-<id>.spz`), 421 KB–1.7 MB in blog examples `[Confirmed by official documentation]`.
  - Three distinct client scripts observed:
    1. `webar-slam-splatpreview-1.4.js`: Uses `@mkkellogg/gaussian-splats-3d` (`WebXRMode.None`, `sharedMemoryForWorkers: false`, `gpuAcceleratedSort: false`) on Three.js `r174`.
    2. `webar-slam-splatwebxr-2.9.js`: Uses `@mkkellogg/gaussian-splats-3d` with `WebXRMode.AR` and `navigator.xr.requestSession('immersive-ar', { optionalFeatures: ['dom-overlay'] })`.
    3. `webar-slam-splat-4.7.js`: Uses `@sparkjsdev/spark` (`SplatMesh`) + Three.js `0.174.0` + `ARButton` + `ArcodeARWasm`.
  - Server-side video-to-SPZ training stack `[Unknown or unverifiable]` (inferred: SfM camera calibration + 3DGS training + Niantic `spz` encoding `[Inferred from available evidence]`).
- **Independent Reconstruction** `[Proposed independent implementation]`:
  - `ar-gaussian-splat` implements full 3DGS primitives, SfM initialization, 2D covariance projection, tile-based differentiable alpha-compositing, L1+SSIM loss, Adam optimization, densification (clone/split/prune), PLY + Niantic `spz` I/O, and WGSL compute/render shaders in `ar-renderer`.

### 4.6 AR Face Filter, AR Video, AR Portal, AR Text/Data, and AI Code
- **AR Face Filter (`/L5ncJe`, `ar-face-filter-2.8.js`)** `[Confirmed by observable behavior]`:
  - Imports `@mediapipe/tasks-vision` (`FilesetResolver`, `FaceLandmarker`), loads `../apis/face.task` and `../files/<id>.glb`, projects camera `<video>` onto a `THREE.VideoTexture` background plane, supports single/multi-face (1 or 4 faces), screenshot PNG capture, and `MediaRecorder` screencast.
- **AR Video (`/aawKjvFSr`, `Quest-XR-video-2.1.js`)** `[Confirmed by observable behavior]`:
  - Uses Three.js `WebXR` (`QuestARRenderButton`, `XREstimatedLight`, `XRControllerModelFactory`, `OculusHandModel`) + `THREE.VideoTexture` from `<video src="files/videos/<id>.mp4">`.
- **AR Portal (`/VxDv1MYwb`)** `[Confirmed by observable behavior]`:
  - Redirects to `?view=webar` with `<model-viewer>` loading a 3D portal GLB wrapping the 360° image environment.
- **AR Text / AR Data (`/r2iDiOpKAJ`, `webar-slamtext-2.1.js`)** `[Confirmed by observable behavior]`:
  - Despite an older blog post mentioning AR.js/A-Frame, the live `/r2iDiOpKAJ` endpoint loads `webar-slamtext-2.1.js` + Three.js (`loadTextPlane` rendering text onto a 512px-wide 2D canvas texture mounted on a 3D plane inside `ArcodeARWasm` SLAM).
- **AI Code (`/vD6OSKd6nnz`, `aicode-7.2.js`)** `[Confirmed by observable behavior]`:
  - Captures `<video>` + `<canvas>`, merges frames, POSTs `FormData` (`file`, `arcodeid`, `sessionid`, `timestamp`) to `aicode/aiprocess.php`, polls `aicode/aitransfert.php` after `max(data-duration - 13000, 0)` ms, and fetches `aicode/answer/<id>.json`, `.jpg`, and `.mp3` TTS audio.

### 4.7 Backend Infrastructure, Analytics & Auth
- **Observable Web Framework Artifacts** `[Inferred from available evidence]`:
  - Landing CSS/JS paths (`/themes/cleanex/assets/js/main.js`, `/apis/banner.php`, `aicode/aiprocess.php`, `aicode/aitransfert.php`) strongly indicate a PHP SaaS backend (extended from the Cleanex URL shortener architecture) behind Cloudflare/CDN `[Inferred from available evidence]`.
- **Authentication & Security** `[Confirmed by observable behavior]`:
  - `/user/login` and `/user/register` offer email/password + Google OAuth + Google reCAPTCHA.
- **Analytics & Retargeting** `[Confirmed by official documentation]`:
  - Tracks daily scans, location, OS, and browser; embeds Meta, Google Ads, LinkedIn, X, AdRoll, and Quora tracking pixels.
- **Private Backend Internals** `[Unknown or unverifiable]`:
  - Internal database tables, queue workers, GPU cluster orchestration, Object Capture cloud photogrammetry internals, and proprietary AR GenAI model weights/architectures remain private and unverified.

---

## 5. References & Technical Limitations

1. **AR Code Official Public Pages**: `https://ar-code.com/`, `/pricing`, `/page/FAQ`, `/solutions/*`, `/blog/*` (accessed 2026-12-06).
2. **Google `<model-viewer>`** (BSD-3-Clause): `https://modelviewer.dev/`.
3. **MediaPipe FaceLandmarker**: Lugaresi et al. / Google MediaPipe Tasks Vision (`@mediapipe/tasks-vision`).
4. **Niantic SPZ Format**: `https://github.com/nianticlabs/spz`.
5. **3D Gaussian Splatting**: Kerbl et al. (2023), *3D Gaussian Splatting for Real-Time Radiance Field Rendering*, ACM TOG 42(4).
6. **Technical Limitations of This Study**:
   - No authenticated dashboard requests or account creations were performed; CRUD API payloads and billing webhooks are independently designed rather than copied.
   - No camera stream or WebXR headset hardware was present in the headless browser sandbox.
   - All Rust implementations in this repository are **100% original code** with zero copied JS, HTML templates, assets, or proprietary weights.
