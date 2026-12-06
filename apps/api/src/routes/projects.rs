use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal};
use ar_core::{ArError, AssetRecord, Permission, ProjectRecord, generate_short_slug};
use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateProjectReq {
    pub name: String,
    pub slug: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateProjectReq {
    pub name: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ShareProjectReq {
    pub member_email: String,
    pub visibility: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProjectDetailResp {
    pub project: ProjectRecord,
    pub assets: Vec<AssetRecord>,
}

pub async fn create_project(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<CreateProjectReq>,
) -> ApiResult<Json<ProjectRecord>> {
    user.require_permission(Permission::ProjectsWrite)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(ApiError(ArError::Validation(
            "project name cannot be empty".into(),
        )));
    }
    let slug = req
        .slug
        .as_deref()
        .map(|s| s.trim().to_lowercase().replace(' ', "-"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("proj-{}", generate_short_slug(8).to_lowercase()));
    let vis = req.visibility.as_deref().unwrap_or("private");
    let proj = state
        .db
        .create_project(
            &user.user_id,
            name,
            &slug,
            req.description.as_deref().unwrap_or(""),
            vis,
        )
        .await
        .map_err(ApiError)?;
    let _ = state
        .db
        .record_audit_log(
            Some(&user.user_id),
            "project.create",
            "project",
            &proj.id,
            None,
            serde_json::json!({ "name": proj.name }),
        )
        .await;
    Ok(Json(proj))
}

pub async fn list_projects(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<ProjectRecord>>> {
    user.require_permission(Permission::ProjectsRead)?;
    let list = state
        .db
        .list_projects_for_user(&user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(list))
}

pub async fn get_project(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<ProjectDetailResp>> {
    user.require_permission(Permission::ProjectsRead)?;
    let project = state
        .db
        .get_project_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let assets = state
        .db
        .list_assets_for_project(&project.id, &project.owner_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(ProjectDetailResp { project, assets }))
}

pub async fn update_project(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    Json(req): Json<UpdateProjectReq>,
) -> ApiResult<Json<ProjectRecord>> {
    user.require_permission(Permission::ProjectsWrite)?;
    let updated = state
        .db
        .update_project_for_owner(
            &id,
            &user.user_id,
            req.name.as_deref(),
            req.description.as_deref(),
            req.visibility.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

pub async fn delete_project(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    user.require_permission(Permission::ProjectsWrite)?;
    state
        .db
        .delete_project_for_owner(&id, &user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub async fn share_project(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    Json(req): Json<ShareProjectReq>,
) -> ApiResult<Json<serde_json::Value>> {
    user.require_permission(Permission::ProjectsWrite)?;
    state
        .db
        .share_project_with_member(
            &id,
            &user.user_id,
            req.member_email.trim(),
            req.visibility.as_deref().unwrap_or("team"),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "shared": true,
        "project_id": id,
        "member_email": req.member_email.trim()
    })))
}
