use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal, extract_header_str};
use ar_core::{GenerationJobRecord, Permission};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde::Deserialize;
use std::sync::atomic::Ordering;

#[derive(Debug, Deserialize)]
pub struct GenericJobReq {
    pub project_id: Option<String>,
    pub experience_id: Option<String>,
    pub priority: Option<i16>,
    #[serde(flatten)]
    pub params: serde_json::Value,
}

async fn enqueue_typed_job(
    state: AppState,
    user: ar_auth::AuthenticatedPrincipal,
    headers: HeaderMap,
    job_type: &str,
    mut req: GenericJobReq,
) -> ApiResult<Json<GenerationJobRecord>> {
    user.require_permission(Permission::JobsCreate)?;
    if let Some(pid) = req.project_id.as_deref() {
        let _ = state
            .db
            .get_project_for_user(pid, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?;
    }
    if let Some(eid) = req.experience_id.as_deref() {
        let _ = state
            .db
            .get_experience_for_user(eid, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?;
    }
    let idem = extract_header_str(&headers, "idempotency-key");
    if !req.params.is_object() {
        req.params = serde_json::json!({});
    }
    let job = state
        .jobs
        .enqueue_job(
            &user.user_id,
            req.project_id.as_deref(),
            req.experience_id.as_deref(),
            job_type,
            req.priority.unwrap_or(50),
            idem,
            req.params,
        )
        .await
        .map_err(ApiError)?;
    state
        .metrics
        .jobs_enqueued_total
        .fetch_add(1, Ordering::Relaxed);
    Ok(Json(job))
}

pub async fn image_to_3d(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "image_to_3d", r).await
}

pub async fn photogrammetry(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "photogrammetry", r).await
}

pub async fn video_to_3d(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "video_to_3d", r).await
}

pub async fn gaussian_splat(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "gaussian_splat", r).await
}

pub async fn ar_text(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "text", r).await
}

pub async fn ar_logo(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "logo", r).await
}

pub async fn ar_photo(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "photo", r).await
}

pub async fn ar_portal(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "portal", r).await
}

pub async fn ar_face_filter(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "face_filter", r).await
}

pub async fn optimize_model(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    Path(asset_id): Path<String>,
    h: HeaderMap,
    Json(mut r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    if let Some(obj) = r.params.as_object_mut() {
        obj.entry("asset_id".to_string())
            .or_insert(serde_json::Value::String(asset_id));
    }
    enqueue_typed_job(s, u, h, "model_optimize", r).await
}

pub async fn convert_model(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    Path(asset_id): Path<String>,
    h: HeaderMap,
    Json(mut r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    if let Some(obj) = r.params.as_object_mut() {
        obj.entry("asset_id".to_string())
            .or_insert(serde_json::Value::String(asset_id));
    }
    enqueue_typed_job(s, u, h, "model_convert", r).await
}

pub async fn analyze_image(
    State(s): State<AppState>,
    AuthPrincipal(u): AuthPrincipal,
    h: HeaderMap,
    Json(r): Json<GenericJobReq>,
) -> ApiResult<Json<GenerationJobRecord>> {
    enqueue_typed_job(s, u, h, "ai_analyze", r).await
}
