# Database Architecture (`DATABASE.md`)

## 1. Engine & Environment Strategy

- **Primary Production Target**: **PostgreSQL 16+** via **SQLx 0.9** (`migrations/postgres/`).
- **Standalone Dev / Test Mirror**: **SQLite** via **SQLx 0.9 (`sqlite-bundled`)** (`migrations/sqlite/`), enabling complete real SQL query, foreign-key, constraint, index, and transaction execution in CI/environments without a running PostgreSQL server (such as the current host where Docker/PostgreSQL daemon is absent).
- **Large Binary Policy**: Raw 3D models (`.glb`, `.usdz`, `.spz`, `.ply`), videos, textures, and point cloud binaries are **never** stored inside SQL `BYTEA`/`BLOB` columns; PostgreSQL stores metadata, content SHA-256 digests, and object storage keys pointing to `ar-storage` (MinIO/S3 or local CAS).

---

## 2. Normalized Entity-Relationship Overview

```mermaid
erDiagram
    users ||--o{ sessions : has
    users ||--o{ api_keys : owns
    users ||--o{ organization_members : belongs
    organizations ||--o{ organization_members : has
    users ||--o{ projects : owns
    projects ||--o{ project_versions : versions
    projects ||--o{ ar_experiences : contains
    ar_experiences ||--o{ experience_versions : snapshots
    ar_experiences ||--o{ qr_codes : resolves
    ar_experiences ||--o{ analytics_events : tracks
    users ||--o{ assets : owns
    assets ||--o{ asset_versions : versions
    assets ||--o{ uploads : ingested_via
    assets ||--o| models : materializes
    models ||--o{ model_versions : versions
    ar_experiences ||--o{ generation_jobs : spawns
    generation_jobs ||--o{ job_attempts : retries
    generation_jobs ||--o{ job_events : emits
    generation_jobs ||--o| reconstruction_sessions : drives
    reconstruction_sessions ||--o{ camera_frames : extracts
    camera_frames ||--o| camera_poses : estimates
    reconstruction_sessions ||--o{ point_clouds : produces
    reconstruction_sessions ||--o{ meshes : produces
    meshes ||--o{ textures : uses
    reconstruction_sessions ||--o{ gaussian_splats : produces
```

---

## 3. Complete Table Inventory (31 Normalized Tables)

1. `users`: `id (UUID PK)`, `email (UNIQUE)`, `username (UNIQUE)`, `password_hash (Argon2id)`, `display_name`, `is_active`, `deleted_at`, `created_at`, `updated_at`.
2. `roles`: `id (UUID PK)`, `name (UNIQUE: admin, creator, viewer, api_service)`, `description`.
3. `permissions`: `id (UUID PK)`, `code (UNIQUE: e.g. projects:write, admin:audit)`, `description`.
4. `role_permissions` & `user_roles`: Normalized many-to-many RBAC mappings (`FK -> roles, permissions, users`).
5. `sessions`: `id (UUID PK)`, `user_id (FK -> users)`, `refresh_token_hash (UNIQUE)`, `token_family_id`, `csrf_token_hash`, `user_agent`, `ip_hash`, `revoked_at`, `expires_at`, `created_at`.
6. `organizations`: `id (UUID PK)`, `name`, `slug (UNIQUE)`, `owner_id (FK -> users)`, `plan_tier`, `created_at`.
7. `organization_members`: `(organization_id, user_id) PK`, `role`, `invited_by`, `joined_at`.
8. `projects`: `id (UUID PK)`, `owner_id (FK -> users)`, `organization_id (FK NULLABLE)`, `name`, `slug`, `description`, `visibility (private|team|public)`, `active_version_id`, `created_at`, `updated_at`.
9. `project_versions`: `id (UUID PK)`, `project_id (FK -> projects)`, `version_number`, `summary`, `created_by`, `created_at` (`UNIQUE(project_id, version_number)`).
10. `ar_experiences`: `id (UUID PK)`, `short_slug (UNIQUE, e.g. 9-char Base62)`, `project_id (FK -> projects)`, `owner_id (FK -> users)`, `title`, `experience_type (model_3d|splat|text|logo|photo|video|portal|face_filter|interactive|ai_code)`, `status (draft|published|archived)`, `visibility (public|private|password)`, `access_password_hash`, `primary_asset_id (FK)`, `usdz_asset_id (FK)`, `live_data_json`, `scene_config_json`, `retargeting_config_json`, `published_at`, `created_at`, `updated_at`.
11. `experience_versions`: `id (UUID PK)`, `experience_id (FK -> ar_experiences)`, `version_number`, `primary_asset_id`, `scene_config_json`, `created_at` (`UNIQUE(experience_id, version_number)`).
12. `assets`: `id (UUID PK)`, `owner_id (FK -> users)`, `project_id (FK)`, `filename`, `asset_kind`, `mime_type`, `sha256 (INDEX)`, `byte_size`, `storage_key`, `status`, `created_at`.
13. `asset_versions`: `id (UUID PK)`, `asset_id (FK -> assets)`, `version_number`, `sha256`, `byte_size`, `storage_key`, `created_at`.
14. `uploads`: `id (UUID PK)`, `owner_id (FK -> users)`, `filename`, `expected_bytes`, `received_bytes`, `chunk_size`, `completed_chunks_json`, `sha256_expected`, `status (initiated|uploading|completed|failed)`, `resulting_asset_id (FK)`, `expires_at`, `created_at`.
15. `models`: `id (UUID PK)`, `owner_id (FK -> users)`, `project_id (FK)`, `name`, `source_format`, `vertex_count`, `triangle_count`, `bounds_min_json`, `bounds_max_json`, `has_uvs`, `has_animations`, `created_at`.
16. `model_versions`: `id (UUID PK)`, `model_id (FK -> models)`, `version_number`, `glb_asset_id (FK)`, `usdz_asset_id (FK)`, `stl_asset_id (FK)`, `lod_level`, `triangle_count`, `created_at`.
17. `model_registry`: `id (UUID PK)`, `name`, `version`, `architecture`, `task`, `license`, `source_repo`, `weights_sha256`, `input_shape_json`, `output_shape_json`, `dtype`, `runtime`, `manifest_json`, `is_verified`, `created_at` (`UNIQUE(name, version)`).
18. `generation_jobs`: `id (UUID PK)`, `owner_id (FK -> users)`, `project_id (FK)`, `experience_id (FK)`, `job_type`, `priority (SMALLINT)`, `status (queued|running|canceling|canceled|succeeded|failed)`, `idempotency_key (UNIQUE NULLABLE per owner)`, `input_payload_json`, `output_payload_json`, `progress_pct`, `error_message`, `cancel_requested`, `locked_by_worker`, `heartbeat_at`, `created_at`, `started_at`, `finished_at`.
19. `job_attempts`: `id (UUID PK)`, `job_id (FK -> generation_jobs)`, `attempt_number`, `worker_id`, `status`, `error_detail`, `started_at`, `finished_at`.
20. `job_events`: `id (BIGSERIAL / INTEGER PK)`, `job_id (FK -> generation_jobs)`, `event_type`, `progress_pct`, `message`, `payload_json`, `created_at`.
21. `reconstruction_sessions`: `id (UUID PK)`, `job_id (FK -> generation_jobs)`, `owner_id (FK)`, `pipeline_mode (sfm_mvs|video_sfm|gaussian_splat|slam_test)`, `frame_count`, `registered_frames`, `sparse_points_count`, `mean_reprojection_error`, `status`, `diagnostics_json`, `created_at`.
22. `camera_frames`: `id (UUID PK)`, `session_id (FK -> reconstruction_sessions)`, `frame_index`, `asset_id (FK -> assets)`, `width`, `height`, `blur_score`, `is_keyframe`, `timestamp_ms`.
23. `camera_poses`: `id (UUID PK)`, `session_id (FK -> reconstruction_sessions)`, `frame_id (FK -> camera_frames UNIQUE)`, `intrinsics_json`, `rotation_quat_json`, `translation_vec_json`, `confidence`.
24. `point_clouds`: `id (UUID PK)`, `session_id (FK)`, `asset_id (FK -> assets)`, `point_count`, `has_normals`, `has_colors`, `created_at`.
25. `meshes`: `id (UUID PK)`, `session_id (FK)`, `asset_id (FK -> assets)`, `vertex_count`, `triangle_count`, `is_watertight`, `created_at`.
26. `textures`: `id (UUID PK)`, `mesh_id (FK -> meshes)`, `asset_id (FK -> assets)`, `map_type (albedo|normal|roughness|metallic|ao)`, `width`, `height`.
27. `gaussian_splats`: `id (UUID PK)`, `session_id (FK)`, `spz_asset_id (FK -> assets)`, `ply_asset_id (FK -> assets)`, `splat_count`, `sh_degree`, `psnr_eval`, `ssim_eval`, `created_at`.
28. `qr_codes`: `id (UUID PK)`, `experience_id (FK -> ar_experiences)`, `owner_id (FK -> users)`, `target_url`, `ec_level (L|M|Q|H)`, `fg_color`, `bg_color`, `logo_asset_id (FK)`, `svg_asset_id (FK)`, `png_asset_id (FK)`, `created_at`.
29. `analytics_events`: `id (UUID PK)`, `experience_id (FK -> ar_experiences)`, `qr_code_id (FK)`, `event_type (qr_scan|viewer_open|ar_launch|hotspot_click|asset_download)`, `os_family`, `browser_family`, `device_type`, `country_code`, `ip_hash`, `referrer_domain`, `created_at`.
30. `api_keys`: `id (UUID PK)`, `owner_id (FK -> users)`, `name`, `key_prefix`, `key_hash (UNIQUE SHA-256)`, `scopes_json`, `last_used_at`, `expires_at`, `revoked_at`, `created_at`.
31. `audit_logs`: `id (UUID PK)`, `actor_user_id (FK)`, `action`, `resource_type`, `resource_id`, `ip_hash`, `metadata_json`, `created_at`.

---

## 4. Isolation, Transactions, Retention & Rollback

- **Ownership Isolation**: Every user-scoped repository query enforces `WHERE owner_id = $user_id` (or active `organization_members` membership check / `admin` RBAC permission), preventing cross-tenant IDOR access to private assets, jobs, and experiences.
- **Transaction Boundaries**: Job claiming (`SELECT ... FOR UPDATE SKIP LOCKED` in PostgreSQL), refresh token rotation (`revoke old + insert new`), and experience publishing (`insert experience_version + update active experience`) execute inside ACID transactions.
- **Data Retention Policies**:
  - Expired/revoked `sessions` purged after 30 days.
  - Incomplete `uploads` cleaned up after 24 hours.
  - `analytics_events` retain only salted SHA-256 `ip_hash` (zero raw IP addresses), enabling GDPR-compliant deletion (`DELETE /api/v1/me` cascades/tombstones user data & purges owned objects).
- **Migrations & Rollback**: Versioned up/down SQL migration scripts (`migrations/postgres/0001_initial.sql`, `migrations/postgres/0001_initial.down.sql`) tracked via SQLx `_sqlx_migrations`.
