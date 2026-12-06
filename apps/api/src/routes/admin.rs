use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal};
use ar_core::{FeatureParityEntry, Permission, default_feature_matrix};
use ar_database::users::AuditLogRow;
use ar_inference::ModelVerificationReport;
use axum::Json;
use axum::extract::State;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct AdminOverviewResp {
    pub uptime_secs: i64,
    pub counts: serde_json::Value,
    pub models_verified: usize,
    pub models_total: usize,
}

pub async fn overview(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<AdminOverviewResp>> {
    user.require_permission(Permission::AdminAuditRead)?;
    let counts = state.db.admin_overview_counts().await.map_err(ApiError)?;
    let models = state.registry.verify_all();
    let verified = models.iter().filter(|m| m.sha256_verified).count();
    let uptime_secs = (chrono::Utc::now() - state.started_at).num_seconds();
    Ok(Json(AdminOverviewResp {
        uptime_secs,
        counts,
        models_verified: verified,
        models_total: models.len(),
    }))
}

pub async fn models(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<ModelVerificationReport>>> {
    user.require_permission(Permission::AdminAuditRead)?;
    Ok(Json(state.registry.verify_all()))
}

pub async fn features(
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<FeatureParityEntry>>> {
    user.require_permission(Permission::ProjectsRead)?;
    Ok(Json(default_feature_matrix()))
}

pub async fn audit_logs(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<AuditLogRow>>> {
    user.require_permission(Permission::AdminAuditRead)?;
    let rows = state.db.list_audit_logs(100).await.map_err(ApiError)?;
    Ok(Json(rows))
}

pub async fn run_maintenance_purge(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<serde_json::Value>> {
    user.require_permission(Permission::AdminUsersManage)?;
    let purged = state.db.purge_expired_retention().await.map_err(ApiError)?;
    let _ = state
        .db
        .record_audit_log(
            Some(&user.user_id),
            "admin.maintenance_purge",
            "system",
            "retention",
            None,
            serde_json::json!({ "purged_rows": purged }),
        )
        .await;
    Ok(Json(serde_json::json!({ "purged_rows": purged })))
}
