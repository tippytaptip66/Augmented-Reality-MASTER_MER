-- AR Platform PostgreSQL Initial Schema (0001_initial.sql)
-- Normalized schema for multi-tenant AR creation, 3D reconstruction, QR delivery, and analytics.

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    display_name TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    deleted_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_users_email ON users (email);

CREATE TABLE IF NOT EXISTS roles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS permissions (
    id TEXT PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS role_permissions (
    role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    permission_id TEXT NOT NULL REFERENCES permissions(id) ON DELETE CASCADE,
    PRIMARY KEY (role_id, permission_id)
);

CREATE TABLE IF NOT EXISTS user_roles (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    assigned_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, role_id)
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    refresh_token_hash TEXT NOT NULL UNIQUE,
    token_family_id TEXT NOT NULL,
    csrf_token_hash TEXT NOT NULL,
    user_agent TEXT,
    ip_hash TEXT,
    revoked_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions (user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_family ON sessions (token_family_id);

CREATE TABLE IF NOT EXISTS organizations (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    plan_tier TEXT NOT NULL DEFAULT 'free',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS organization_members (
    organization_id TEXT NOT NULL REFERENCES organizations(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    member_role TEXT NOT NULL DEFAULT 'editor',
    invited_by TEXT REFERENCES users(id) ON DELETE SET NULL,
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (organization_id, user_id)
);

CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    organization_id TEXT REFERENCES organizations(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'private',
    active_version_id TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (owner_id, slug)
);
CREATE INDEX IF NOT EXISTS idx_projects_owner ON projects (owner_id);

CREATE TABLE IF NOT EXISTS project_versions (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    version_number INTEGER NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (project_id, version_number)
);

CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    filename TEXT NOT NULL,
    asset_kind TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    byte_size BIGINT NOT NULL,
    storage_key TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'ready',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_assets_owner ON assets (owner_id);
CREATE INDEX IF NOT EXISTS idx_assets_sha256 ON assets (sha256);

CREATE TABLE IF NOT EXISTS asset_versions (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    version_number INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    byte_size BIGINT NOT NULL,
    storage_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (asset_id, version_number)
);

CREATE TABLE IF NOT EXISTS uploads (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    filename TEXT NOT NULL,
    asset_kind TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    expected_bytes BIGINT NOT NULL,
    received_bytes BIGINT NOT NULL DEFAULT 0,
    chunk_size BIGINT NOT NULL,
    completed_chunks_json TEXT NOT NULL DEFAULT '[]',
    sha256_expected TEXT,
    status TEXT NOT NULL DEFAULT 'initiated',
    resulting_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_uploads_owner ON uploads (owner_id);

CREATE TABLE IF NOT EXISTS ar_experiences (
    id TEXT PRIMARY KEY,
    short_slug TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    experience_type TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    visibility TEXT NOT NULL DEFAULT 'public',
    access_password_hash TEXT,
    primary_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    usdz_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    stl_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    live_data_json TEXT NOT NULL DEFAULT '{}',
    scene_config_json TEXT NOT NULL DEFAULT '{}',
    retargeting_config_json TEXT NOT NULL DEFAULT '{}',
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_experiences_owner ON ar_experiences (owner_id);
CREATE INDEX IF NOT EXISTS idx_experiences_slug ON ar_experiences (short_slug);

CREATE TABLE IF NOT EXISTS experience_versions (
    id TEXT PRIMARY KEY,
    experience_id TEXT NOT NULL REFERENCES ar_experiences(id) ON DELETE CASCADE,
    version_number INTEGER NOT NULL,
    primary_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    scene_config_json TEXT NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (experience_id, version_number)
);

CREATE TABLE IF NOT EXISTS models (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    name TEXT NOT NULL,
    source_format TEXT NOT NULL,
    vertex_count INTEGER NOT NULL DEFAULT 0,
    triangle_count INTEGER NOT NULL DEFAULT 0,
    bounds_min_json TEXT NOT NULL DEFAULT '[0,0,0]',
    bounds_max_json TEXT NOT NULL DEFAULT '[0,0,0]',
    has_uvs BOOLEAN NOT NULL DEFAULT FALSE,
    has_animations BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS model_versions (
    id TEXT PRIMARY KEY,
    model_id TEXT NOT NULL REFERENCES models(id) ON DELETE CASCADE,
    version_number INTEGER NOT NULL,
    glb_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    usdz_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    stl_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    lod_level INTEGER NOT NULL DEFAULT 0,
    triangle_count INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (model_id, version_number, lod_level)
);

CREATE TABLE IF NOT EXISTS model_registry (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    architecture TEXT NOT NULL,
    task TEXT NOT NULL,
    license TEXT NOT NULL,
    source_repo TEXT NOT NULL,
    weights_sha256 TEXT NOT NULL,
    input_shape_json TEXT NOT NULL,
    output_shape_json TEXT NOT NULL,
    dtype TEXT NOT NULL,
    runtime TEXT NOT NULL,
    manifest_json TEXT NOT NULL,
    is_verified BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (name, version)
);

CREATE TABLE IF NOT EXISTS generation_jobs (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    experience_id TEXT REFERENCES ar_experiences(id) ON DELETE SET NULL,
    job_type TEXT NOT NULL,
    priority SMALLINT NOT NULL DEFAULT 5,
    status TEXT NOT NULL DEFAULT 'queued',
    idempotency_key TEXT,
    input_payload_json TEXT NOT NULL,
    output_payload_json TEXT,
    progress_pct SMALLINT NOT NULL DEFAULT 0,
    error_message TEXT,
    cancel_requested BOOLEAN NOT NULL DEFAULT FALSE,
    locked_by_worker TEXT,
    heartbeat_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    started_at TIMESTAMPTZ,
    finished_at TIMESTAMPTZ,
    UNIQUE (owner_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_jobs_status_priority ON generation_jobs (status, priority DESC, created_at ASC);
CREATE INDEX IF NOT EXISTS idx_jobs_owner ON generation_jobs (owner_id);

CREATE TABLE IF NOT EXISTS job_attempts (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES generation_jobs(id) ON DELETE CASCADE,
    attempt_number INTEGER NOT NULL,
    worker_id TEXT NOT NULL,
    status TEXT NOT NULL,
    error_detail TEXT,
    started_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at TIMESTAMPTZ,
    UNIQUE (job_id, attempt_number)
);

CREATE TABLE IF NOT EXISTS job_events (
    id BIGSERIAL PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES generation_jobs(id) ON DELETE CASCADE,
    event_type TEXT NOT NULL,
    progress_pct SMALLINT NOT NULL DEFAULT 0,
    message TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_job_events_job ON job_events (job_id, id);

CREATE TABLE IF NOT EXISTS reconstruction_sessions (
    id TEXT PRIMARY KEY,
    job_id TEXT NOT NULL REFERENCES generation_jobs(id) ON DELETE CASCADE,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    pipeline_mode TEXT NOT NULL,
    frame_count INTEGER NOT NULL DEFAULT 0,
    registered_frames INTEGER NOT NULL DEFAULT 0,
    sparse_points_count INTEGER NOT NULL DEFAULT 0,
    mean_reprojection_error DOUBLE PRECISION,
    status TEXT NOT NULL DEFAULT 'running',
    diagnostics_json TEXT NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS camera_frames (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES reconstruction_sessions(id) ON DELETE CASCADE,
    frame_index INTEGER NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    blur_score DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    is_keyframe BOOLEAN NOT NULL DEFAULT FALSE,
    timestamp_ms BIGINT NOT NULL DEFAULT 0,
    UNIQUE (session_id, frame_index)
);

CREATE TABLE IF NOT EXISTS camera_poses (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES reconstruction_sessions(id) ON DELETE CASCADE,
    frame_id TEXT NOT NULL UNIQUE REFERENCES camera_frames(id) ON DELETE CASCADE,
    intrinsics_json TEXT NOT NULL,
    rotation_quat_json TEXT NOT NULL,
    translation_vec_json TEXT NOT NULL,
    confidence DOUBLE PRECISION NOT NULL DEFAULT 1.0
);

CREATE TABLE IF NOT EXISTS point_clouds (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES reconstruction_sessions(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    point_count INTEGER NOT NULL DEFAULT 0,
    has_normals BOOLEAN NOT NULL DEFAULT FALSE,
    has_colors BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS meshes (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES reconstruction_sessions(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    vertex_count INTEGER NOT NULL DEFAULT 0,
    triangle_count INTEGER NOT NULL DEFAULT 0,
    is_watertight BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS textures (
    id TEXT PRIMARY KEY,
    mesh_id TEXT NOT NULL REFERENCES meshes(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    map_type TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS gaussian_splats (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES reconstruction_sessions(id) ON DELETE CASCADE,
    spz_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    ply_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    splat_count INTEGER NOT NULL DEFAULT 0,
    sh_degree SMALLINT NOT NULL DEFAULT 0,
    psnr_eval DOUBLE PRECISION,
    ssim_eval DOUBLE PRECISION,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS qr_codes (
    id TEXT PRIMARY KEY,
    experience_id TEXT NOT NULL REFERENCES ar_experiences(id) ON DELETE CASCADE,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_url TEXT NOT NULL,
    ec_level TEXT NOT NULL DEFAULT 'H',
    fg_color TEXT NOT NULL DEFAULT '#0F172A',
    bg_color TEXT NOT NULL DEFAULT '#FFFFFF',
    logo_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    svg_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    png_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_qrcodes_experience ON qr_codes (experience_id);

CREATE TABLE IF NOT EXISTS analytics_events (
    id TEXT PRIMARY KEY,
    experience_id TEXT NOT NULL REFERENCES ar_experiences(id) ON DELETE CASCADE,
    qr_code_id TEXT REFERENCES qr_codes(id) ON DELETE SET NULL,
    event_type TEXT NOT NULL,
    os_family TEXT NOT NULL DEFAULT 'unknown',
    browser_family TEXT NOT NULL DEFAULT 'unknown',
    device_type TEXT NOT NULL DEFAULT 'unknown',
    country_code TEXT NOT NULL DEFAULT 'ZZ',
    ip_hash TEXT NOT NULL,
    referrer_domain TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_analytics_exp_time ON analytics_events (experience_id, created_at);

CREATE TABLE IF NOT EXISTS api_keys (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key_prefix TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    scopes_json TEXT NOT NULL DEFAULT '["read","write"]',
    last_used_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_api_keys_owner ON api_keys (owner_id);

CREATE TABLE IF NOT EXISTS audit_logs (
    id TEXT PRIMARY KEY,
    actor_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    action TEXT NOT NULL,
    resource_type TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    ip_hash TEXT,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_audit_actor_time ON audit_logs (actor_user_id, created_at);
