use crate::routes;
use ar_core::error::{ApiErrorBody, ApiErrorEnvelope};
use ar_core::{
    ArExperienceRecord, AssetRecord, GenerationJobRecord, ProjectRecord, QrCodeRecord, UserSummary,
};
use utoipa::OpenApi;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "AR Platform Independent Rust API",
        version = "0.1.0",
        description = "Self-hostable clean-room AR generation, 3D reconstruction, dynamic QR, and WebXR runtime API implemented in Rust."
    ),
    paths(
        routes::auth::register,
        routes::auth::login,
    ),
    components(
        schemas(
            ApiErrorBody,
            ApiErrorEnvelope,
            UserSummary,
            ProjectRecord,
            AssetRecord,
            ArExperienceRecord,
            GenerationJobRecord,
            QrCodeRecord,
            routes::auth::RegisterReq,
            routes::auth::LoginReq,
            routes::auth::RefreshReq,
            routes::auth::CreateApiKeyReq,
            routes::auth::CreateApiKeyResp,
            routes::projects::CreateProjectReq,
            routes::projects::UpdateProjectReq,
            routes::projects::ShareProjectReq,
            routes::projects::ProjectDetailResp,
            routes::assets::InitUploadReq,
            routes::assets::AssetDetailResp,
        )
    ),
    tags(
        (name = "AR Platform", description = "Authentication, projects, assets, 3D/CV pipelines, AR experiences, QR codes, analytics, and admin")
    )
)]
pub struct ApiDoc;
