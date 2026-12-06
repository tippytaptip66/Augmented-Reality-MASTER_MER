# REST, WebSocket, and SSE API Specification (`API.md`)

Base path: `/api/v1` (public AR route `/ar/{experience_id}` at root).
OpenAPI 3.1 JSON generated at runtime via **Utoipa**: `GET /api-docs/openapi.json`, Swagger UI at `GET /docs`.

---

## 1. Authentication & Security Headers

- **Bearer JWT**: `Authorization: Bearer <access_jwt>` (15-minute TTL, HS256/EdDSA verified).
- **API Key**: `X-API-Key: ark_<prefix>_<secret>` or `Authorization: Bearer ark_<...>` (SHA-256 hashed in `api_keys`).
- **Cookie + CSRF**: When refresh tokens are sent via `HttpOnly; SameSite=Lax; Secure` cookies, state-changing requests require `X-CSRF-Token` matching the hashed session token.
- **Idempotency**: Generation endpoints accept `Idempotency-Key: <uuid>` to prevent duplicate GPU jobs on retries.
- **Standard Error Envelope**:
  ```json
  {
    "error": {
      "code": "INVALID_FORMAT",
      "message": "Uploaded file magic bytes do not match declared extension.",
      "request_id": "0195f..."
    }
  }
  ```

---

## 2. Versioned Endpoints

### 2.1 Authentication
- `POST /api/v1/auth/register` -> `201 Created` `{ user, access_token, refresh_token, csrf_token }`
- `POST /api/v1/auth/login` -> `200 OK` `{ user, access_token, refresh_token, csrf_token }`
- `POST /api/v1/auth/logout` -> `204 No Content` (revokes refresh token family)
- `POST /api/v1/auth/refresh` -> `200 OK` `{ access_token, refresh_token }` (rotates refresh token; reuse revokes entire token family!)

### 2.2 Projects & Sharing
- `GET /api/v1/projects` -> `200 OK` `{ items: [Project], total }`
- `POST /api/v1/projects` -> `201 Created` `Project`
- `GET /api/v1/projects/{id}` -> `200 OK` `Project`
- `PATCH /api/v1/projects/{id}` -> `200 OK` `Project`
- `DELETE /api/v1/projects/{id}` -> `204 No Content`
- `POST /api/v1/projects/{id}/share` -> `200 OK` `{ visibility, members }`

### 2.3 Assets & Resumable Uploads
- `POST /api/v1/assets/upload` -> `201 Created` `Asset` (multipart upload, checks size limit & magic bytes, SHA-256 deduplicates)
- `POST /api/v1/assets/upload/init` -> `201 Created` `{ upload_id, chunk_size }` (resumable upload init)
- `PUT /api/v1/assets/upload/{upload_id}/chunk?index=0` -> `200 OK` `{ received_bytes, complete }`
- `POST /api/v1/assets/upload/{upload_id}/complete` -> `201 Created` `Asset`
- `GET /api/v1/assets/{id}` -> `200 OK` `{ asset, signed_download_url, expires_at }`
- `GET /api/v1/assets/{id}/download?token=...&exp=...` -> `200 OK` (streaming binary with `Content-Disposition` & `X-Content-Type-Options: nosniff`)
- `DELETE /api/v1/assets/{id}` -> `204 No Content`

### 2.4 Generation & Processing Pipelines (Async `202 Accepted` -> `Job`)
- `POST /api/v1/generate/image-to-3d` `{ project_id, asset_id, target_triangles?, mode? }`
- `POST /api/v1/generate/photogrammetry` `{ project_id, asset_ids: [UUID], use_colmap_if_available? }`
- `POST /api/v1/generate/video-to-3d` `{ project_id, video_asset_id, target_keyframes?, output_mode: "mesh"|"splat" }`
- `POST /api/v1/generate/gaussian-splat` `{ project_id, asset_ids_or_video_id, iterations?, sh_degree? }`
- `POST /api/v1/generate/text` `{ project_id, text, font_asset_id?, depth?, bevel?, color_hex? }`
- `POST /api/v1/generate/logo` `{ project_id, asset_id, depth?, bevel?, color_hex? }`
- `POST /api/v1/generate/photo` `{ project_id, asset_id, frame_style?, depth_relief? }`
- `POST /api/v1/generate/portal` `{ project_id, equirect_asset_id, portal_width?, portal_height? }`
- `POST /api/v1/generate/face-filter` `{ project_id, asset_id, anchor_zone: "forehead"|"glasses"|"full_face" }`
- `POST /api/v1/generate/optimize` `{ project_id, model_asset_id, target_ratio }`
- `POST /api/v1/generate/convert` `{ project_id, model_asset_id, target_format: "glb"|"usdz"|"obj"|"stl"|"ply" }`
- `POST /api/v1/generate/ai-analyze` `{ project_id, image_asset_id, prompt? }`

### 2.5 Jobs & Real-Time Progress
- `GET /api/v1/jobs/{id}` -> `200 OK` `JobStatus`
- `POST /api/v1/jobs/{id}/cancel` -> `200 OK` `{ status: "canceling" | "canceled" }`
- `GET /api/v1/jobs/{id}/events` -> `200 OK` `text/event-stream` (SSE real-time progress events)
- `GET /api/v1/jobs/{id}/ws` -> `101 Switching Protocols` (WebSocket real-time events)

### 2.6 AR Experiences & AR Data API
- `POST /api/v1/experiences` -> `201 Created` `ArExperience`
- `GET /api/v1/experiences/{id}` -> `200 OK` `ArExperience`
- `PATCH /api/v1/experiences/{id}` -> `200 OK` `ArExperience`
- `POST /api/v1/experiences/{id}/publish` -> `200 OK` `{ experience, public_url }`
- `POST /api/v1/experiences/{id}/data` -> `200 OK` (AR Data API live text/JSON payload update without altering QR code!)

### 2.7 Dynamic QR Codes & Public AR Resolution
- `POST /api/v1/qrcodes` `{ experience_id, ec_level?, fg_color?, bg_color?, logo_asset_id? }` -> `201 Created` `QrCode`
- `GET /api/v1/qrcodes/{id}` -> `200 OK` `{ qr, svg_url, png_url }`
- `GET /api/v1/qrcodes/{id}/image?format=svg|png` -> `200 OK` (`image/svg+xml` or `image/png`)
- `GET /ar/{experience_id}` -> `200 OK` (Public capability-routed AR Experience viewer HTML/WASM launch page; logs privacy-preserving scan analytics; returns `401/403` for private/password-protected experiences until verified)

### 2.8 Analytics, Model Registry, User & Admin
- `GET /api/v1/analytics/{experience_id}` -> `200 OK` `{ total_scans, daily_series, os_breakdown, browser_breakdown, event_breakdown }`
- `POST /api/v1/analytics/{experience_id}/event` -> `202 Accepted`
- `GET /api/v1/models` -> `200 OK` `[ModelManifest]`
- `GET /api/v1/models/{id}` -> `200 OK` `ModelManifest`
- `GET /api/v1/me` / `PATCH /api/v1/me` / `DELETE /api/v1/me`
- `GET /api/v1/api-keys` / `POST /api/v1/api-keys` / `DELETE /api/v1/api-keys/{id}`
- `GET /api/v1/admin/overview` / `GET /api/v1/admin/audit-logs` / `PATCH /api/v1/admin/users/{id}/role`
