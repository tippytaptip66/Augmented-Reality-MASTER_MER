use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserSummary {
    pub id: String,
    pub email: String,
    pub username: String,
    pub display_name: String,
    pub roles: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProjectRecord {
    pub id: String,
    pub owner_id: String,
    pub organization_id: Option<String>,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub visibility: String,
    pub active_version_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssetRecord {
    pub id: String,
    pub owner_id: String,
    pub project_id: Option<String>,
    pub filename: String,
    pub asset_kind: String,
    pub mime_type: String,
    pub sha256: String,
    pub byte_size: i64,
    pub storage_key: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExperienceType {
    Model3d,
    Splat,
    Text,
    Logo,
    Photo,
    Video,
    Portal,
    FaceFilter,
    Interactive,
    AiCode,
}

impl ExperienceType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Model3d => "model_3d",
            Self::Splat => "splat",
            Self::Text => "text",
            Self::Logo => "logo",
            Self::Photo => "photo",
            Self::Video => "video",
            Self::Portal => "portal",
            Self::FaceFilter => "face_filter",
            Self::Interactive => "interactive",
            Self::AiCode => "ai_code",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ArExperienceRecord {
    pub id: String,
    pub short_slug: String,
    pub project_id: String,
    pub owner_id: String,
    pub title: String,
    pub experience_type: String,
    pub status: String,
    pub visibility: String,
    pub has_password: bool,
    pub primary_asset_id: Option<String>,
    pub usdz_asset_id: Option<String>,
    pub stl_asset_id: Option<String>,
    pub live_data_json: serde_json::Value,
    pub scene_config_json: serde_json::Value,
    pub retargeting_config_json: serde_json::Value,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Canceling,
    Canceled,
    Succeeded,
    Failed,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Canceling => "canceling",
            Self::Canceled => "canceled",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GenerationJobRecord {
    pub id: String,
    pub owner_id: String,
    pub project_id: Option<String>,
    pub experience_id: Option<String>,
    pub job_type: String,
    pub priority: i16,
    pub status: String,
    pub idempotency_key: Option<String>,
    pub input_payload_json: serde_json::Value,
    pub output_payload_json: Option<serde_json::Value>,
    pub progress_pct: i16,
    pub error_message: Option<String>,
    pub cancel_requested: bool,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobEventRecord {
    pub id: i64,
    pub job_id: String,
    pub event_type: String,
    pub progress_pct: i16,
    pub message: String,
    pub payload_json: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct QrCodeRecord {
    pub id: String,
    pub experience_id: String,
    pub owner_id: String,
    pub target_url: String,
    pub ec_level: String,
    pub fg_color: String,
    pub bg_color: String,
    pub logo_asset_id: Option<String>,
    pub svg_asset_id: Option<String>,
    pub png_asset_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModelManifestEntry {
    pub name: String,
    pub version: String,
    pub architecture: String,
    pub task: String,
    pub license: String,
    pub source_repo: String,
    pub relative_path: String,
    pub weights_sha256: String,
    pub input_shape: Vec<usize>,
    pub output_shape: Vec<usize>,
    pub dtype: String,
    pub runtime: String,
    pub supported_providers: Vec<String>,
    pub min_ram_mb: u64,
    pub min_vram_mb: u64,
    pub known_limitations: Vec<String>,
}
