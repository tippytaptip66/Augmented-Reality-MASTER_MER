use crate::state::{
    ApiError, ApiResult, AppState, AuthPrincipal, extract_client_ip, extract_header_str,
};
use ar_analytics::{export_summary_csv, record_scan};
use ar_core::Permission;
use ar_database::experiences::AnalyticsSummary;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct RecordAnalyticsReq {
    pub experience_id: String,
    pub qr_code_id: Option<String>,
    pub event_type: String,
}

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    pub format: Option<String>,
}

pub async fn post_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RecordAnalyticsReq>,
) -> ApiResult<Json<serde_json::Value>> {
    let ip = extract_client_ip(&headers);
    state.enforce_rate_limit(&format!("analytics:{ip}"), 180)?;
    let (exp, _) = state
        .db
        .resolve_public_experience(&req.experience_id)
        .await
        .map_err(ApiError)?;
    let ua = extract_header_str(&headers, "user-agent").unwrap_or("");
    let referrer = extract_header_str(&headers, "referer");
    let event = match req.event_type.as_str() {
        "qr_scan" | "viewer_open" | "ar_launch" | "interaction_click" | "session_end" => {
            req.event_type.as_str()
        }
        _ => "viewer_open",
    };

    record_scan(
        &state.db,
        &state.cfg.signed_url_secret,
        &exp.id,
        req.qr_code_id.as_deref(),
        event,
        ua,
        &ip,
        referrer,
    )
    .await
    .map_err(ApiError)?;
    Ok(Json(
        serde_json::json!({ "recorded": true, "experience_id": exp.id }),
    ))
}

pub async fn get_experience_analytics(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<AnalyticsSummary>> {
    user.require_permission(Permission::AnalyticsRead)?;
    let _ = state
        .db
        .get_experience_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let summary = state
        .db
        .get_analytics_summary(&id)
        .await
        .map_err(ApiError)?;
    Ok(Json(summary))
}

pub async fn export_experience_analytics(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    Query(q): Query<ExportQuery>,
) -> ApiResult<Response> {
    user.require_permission(Permission::AnalyticsRead)?;
    let _ = state
        .db
        .get_experience_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let summary = state
        .db
        .get_analytics_summary(&id)
        .await
        .map_err(ApiError)?;

    if q.format.as_deref() == Some("json") {
        return Ok((StatusCode::OK, Json(summary)).into_response());
    }
    let csv = export_summary_csv(&summary);
    let mut resp = (StatusCode::OK, csv).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"ar_analytics.csv\""),
    );
    Ok(resp)
}
