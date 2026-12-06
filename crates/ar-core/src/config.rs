use serde::{Deserialize, Serialize};
use std::env;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformConfig {
    pub env: String,
    pub host: String,
    pub port: u16,
    pub public_base_url: String,
    pub cors_allowed_origins: Vec<String>,
    pub database_url: String,
    pub db_max_connections: u32,
    pub redis_url: String,
    pub use_inprocess_broker: bool,
    pub storage_backend: String,
    pub local_storage_dir: String,
    pub s3_endpoint: String,
    pub s3_bucket: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    pub s3_region: String,
    pub jwt_secret: String,
    pub signed_url_secret: String,
    pub access_token_ttl_secs: i64,
    pub refresh_token_ttl_secs: i64,
    pub max_model_upload_bytes: usize,
    pub max_video_upload_bytes: usize,
    pub worker_concurrency: usize,
    pub max_queue_depth: usize,
    pub models_dir: String,
    pub allow_unverified_models: bool,
    pub ffmpeg_bin: String,
    pub colmap_bin: String,
    pub ort_lib_path: Option<String>,
}

impl PlatformConfig {
    pub fn from_env() -> Self {
        Self {
            env: env_or("AR_ENV", "development"),
            host: env_or("AR_HOST", "127.0.0.1"),
            port: env_parse("AR_PORT", 8080),
            public_base_url: env_or("AR_PUBLIC_BASE_URL", "http://127.0.0.1:8080"),
            cors_allowed_origins: env_or(
                "AR_CORS_ALLOWED_ORIGINS",
                "http://127.0.0.1:8080,http://localhost:8080,http://127.0.0.1:3000",
            )
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
            database_url: env_or("DATABASE_URL", "sqlite://./data/ar_platform.db?mode=rwc"),
            db_max_connections: env_parse("AR_DB_MAX_CONNECTIONS", 16),
            redis_url: env_or("REDIS_URL", "redis://127.0.0.1:6379"),
            use_inprocess_broker: env_bool("AR_USE_INPROCESS_BROKER", true),
            storage_backend: env_or("AR_STORAGE_BACKEND", "local"),
            local_storage_dir: env_or("AR_LOCAL_STORAGE_DIR", "./data/storage"),
            s3_endpoint: env_or("AR_S3_ENDPOINT", "http://127.0.0.1:9000"),
            s3_bucket: env_or("AR_S3_BUCKET", "ar-assets"),
            s3_access_key: env_or("AR_S3_ACCESS_KEY", "minioadmin"),
            s3_secret_key: env_or("AR_S3_SECRET_KEY", "minioadmin"),
            s3_region: env_or("AR_S3_REGION", "us-east-1"),
            jwt_secret: env_or(
                "AR_JWT_SECRET",
                "dev-only-change-me-32-bytes-minimum-secret-key",
            ),
            signed_url_secret: env_or(
                "AR_SIGNED_URL_SECRET",
                "dev-only-change-me-signed-url-hmac-secret-key",
            ),
            access_token_ttl_secs: env_parse("AR_ACCESS_TOKEN_TTL_SECS", 900),
            refresh_token_ttl_secs: env_parse("AR_REFRESH_TOKEN_TTL_SECS", 2_592_000),
            max_model_upload_bytes: env_parse("AR_MAX_MODEL_UPLOAD_BYTES", 26_214_400),
            max_video_upload_bytes: env_parse("AR_MAX_VIDEO_UPLOAD_BYTES", 262_144_000),
            worker_concurrency: env_parse("AR_WORKER_CONCURRENCY", 4),
            max_queue_depth: env_parse("AR_MAX_QUEUE_DEPTH", 256),
            models_dir: env_or("AR_MODELS_DIR", "./models"),
            allow_unverified_models: env_bool("AR_ALLOW_UNVERIFIED_MODELS", false),
            ffmpeg_bin: env_or("AR_FFMPEG_BIN", "ffmpeg"),
            colmap_bin: env_or("AR_COLMAP_BIN", "colmap"),
            ort_lib_path: env::var("AR_ORT_LIB_PATH").ok().filter(|v| !v.is_empty()),
        }
    }

    pub fn test_defaults(db_url: String, storage_dir: String) -> Self {
        let mut cfg = Self::from_env();
        cfg.env = "test".to_string();
        cfg.database_url = db_url;
        cfg.local_storage_dir = storage_dir;
        cfg.storage_backend = "local".to_string();
        cfg.use_inprocess_broker = true;
        cfg
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse::<T>().ok())
        .unwrap_or(default)
}

fn env_bool(key: &str, default: bool) -> bool {
    env::var(key)
        .ok()
        .map(|v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(default)
}
