use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal};
use ar_auth::AuthService;
use ar_core::{ArExperienceRecord, Permission};
use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct CreateExperienceReq {
    pub project_id: String,
    pub title: String,
    pub experience_type: String,
    pub primary_asset_id: Option<String>,
    pub usdz_asset_id: Option<String>,
    pub stl_asset_id: Option<String>,
    pub scene_config_json: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateExperienceReq {
    pub title: Option<String>,
    pub visibility: Option<String>,
    pub primary_asset_id: Option<String>,
    pub usdz_asset_id: Option<String>,
    pub scene_config_json: Option<serde_json::Value>,
    pub retargeting_config_json: Option<serde_json::Value>,
    pub access_password: Option<String>,
}

pub async fn create_experience(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<CreateExperienceReq>,
) -> ApiResult<Json<ArExperienceRecord>> {
    user.require_permission(Permission::ExperiencesWrite)?;
    let _ = state
        .db
        .get_project_for_user(&req.project_id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let created = state
        .db
        .create_experience(
            &user.user_id,
            &req.project_id,
            req.title.trim(),
            req.experience_type.trim(),
            req.primary_asset_id.as_deref(),
            req.usdz_asset_id.as_deref(),
            req.stl_asset_id.as_deref(),
            req.scene_config_json
                .unwrap_or_else(|| serde_json::json!({})),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(created))
}

pub async fn list_experiences(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<ArExperienceRecord>>> {
    user.require_permission(Permission::ExperiencesRead)?;
    let list = state
        .db
        .list_experiences_for_user(&user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(list))
}

pub async fn get_experience(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<ArExperienceRecord>> {
    user.require_permission(Permission::ExperiencesRead)?;
    let item = state
        .db
        .get_experience_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    Ok(Json(item))
}

pub async fn update_experience(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    Json(req): Json<UpdateExperienceReq>,
) -> ApiResult<Json<ArExperienceRecord>> {
    user.require_permission(Permission::ExperiencesWrite)?;
    let pw_hash = match req.access_password {
        Some(raw) if raw.is_empty() => Some(None),
        Some(raw) => Some(Some(AuthService::hash_password(&raw).map_err(ApiError)?)),
        None => None,
    };
    let updated = state
        .db
        .update_experience_for_owner(
            &id,
            &user.user_id,
            req.title.as_deref(),
            req.visibility.as_deref(),
            req.primary_asset_id.as_deref(),
            req.usdz_asset_id.as_deref(),
            req.scene_config_json,
            req.retargeting_config_json,
            pw_hash.as_ref().map(|o| o.as_deref()),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

pub async fn update_live_data(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    Json(live_data): Json<serde_json::Value>,
) -> ApiResult<Json<ArExperienceRecord>> {
    user.require_permission(Permission::ExperiencesWrite)?;
    let updated = state
        .db
        .update_experience_live_data(&id, &user.user_id, live_data)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

pub async fn publish_experience(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<ArExperienceRecord>> {
    user.require_permission(Permission::ExperiencesPublish)?;
    let updated = state
        .db
        .publish_experience(&id, &user.user_id)
        .await
        .map_err(ApiError)?;
    let _ = state
        .db
        .record_audit_log(
            Some(&user.user_id),
            "experience.publish",
            "ar_experience",
            &id,
            None,
            serde_json::json!({ "short_slug": updated.short_slug }),
        )
        .await;
    Ok(Json(updated))
}
