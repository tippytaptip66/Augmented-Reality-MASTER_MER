use crate::state::{
    ApiError, ApiResult, AppState, AuthPrincipal, extract_client_ip, extract_header_str,
};
use ar_analytics::hash_visitor_ip;
use ar_auth::AuthTokens;
use ar_core::{ArError, UserSummary};
use ar_database::users::ApiKeyRow;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Deserialize, ToSchema)]
pub struct RegisterReq {
    pub email: String,
    pub username: String,
    pub password: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginReq {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct RefreshReq {
    pub refresh_token: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateMeReq {
    pub display_name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateApiKeyReq {
    pub name: String,
    pub scopes: Option<Vec<String>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CreateApiKeyResp {
    pub plaintext_key: String,
    pub id: String,
    pub name: String,
    pub key_prefix: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    request_body = RegisterReq,
    responses((status = 200, description = "Registered", body = serde_json::Value))
)]
pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterReq>,
) -> ApiResult<Json<AuthTokens>> {
    let ip = extract_client_ip(&headers);
    state.enforce_rate_limit(&format!("auth:{ip}"), 30)?;
    let ip_h = hash_visitor_ip(&state.cfg.signed_url_secret, &ip);
    let ua = extract_header_str(&headers, "user-agent");
    let display = req
        .display_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&req.username);
    let tokens = state
        .auth
        .register(
            &req.email,
            &req.username,
            &req.password,
            display,
            ua,
            Some(&ip_h),
        )
        .await
        .map_err(ApiError)?;
    let _ = state
        .db
        .record_audit_log(
            Some(&tokens.user.id),
            "auth.register",
            "user",
            &tokens.user.id,
            Some(&ip_h),
            serde_json::json!({ "email": tokens.user.email }),
        )
        .await;
    Ok(Json(tokens))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginReq,
    responses((status = 200, description = "Authenticated"))
)]
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> ApiResult<Json<AuthTokens>> {
    let ip = extract_client_ip(&headers);
    state.enforce_rate_limit(&format!("auth:{ip}"), 30)?;
    let ip_h = hash_visitor_ip(&state.cfg.signed_url_secret, &ip);
    let ua = extract_header_str(&headers, "user-agent");
    let tokens = state
        .auth
        .login(&req.email, &req.password, ua, Some(&ip_h))
        .await
        .map_err(ApiError)?;
    Ok(Json(tokens))
}

pub async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RefreshReq>,
) -> ApiResult<Json<AuthTokens>> {
    let ip = extract_client_ip(&headers);
    let ip_h = hash_visitor_ip(&state.cfg.signed_url_secret, &ip);
    let ua = extract_header_str(&headers, "user-agent");
    let tokens = state
        .auth
        .refresh(&req.refresh_token, ua, Some(&ip_h))
        .await
        .map_err(ApiError)?;
    Ok(Json(tokens))
}

pub async fn logout(
    State(state): State<AppState>,
    Json(req): Json<RefreshReq>,
) -> ApiResult<Json<serde_json::Value>> {
    state
        .auth
        .logout(&req.refresh_token)
        .await
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({ "revoked": true })))
}

pub async fn me(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<UserSummary>> {
    let summary = state
        .db
        .get_user_summary(&user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(summary))
}

pub async fn update_me(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<UpdateMeReq>,
) -> ApiResult<Json<UserSummary>> {
    if req.display_name.trim().is_empty() {
        return Err(ApiError(ArError::Validation(
            "display_name cannot be empty".into(),
        )));
    }
    state
        .db
        .update_user_display_name(&user.user_id, req.display_name.trim())
        .await
        .map_err(ApiError)?;
    let summary = state
        .db
        .get_user_summary(&user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(summary))
}

pub async fn create_api_key(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<CreateApiKeyReq>,
) -> ApiResult<Json<CreateApiKeyResp>> {
    if req.name.trim().is_empty() {
        return Err(ApiError(ArError::Validation("key name required".into())));
    }
    let scopes = req
        .scopes
        .unwrap_or_else(|| vec!["projects:write".into(), "jobs:write".into()]);
    let (plaintext_key, row) = state
        .auth
        .generate_api_key(&user.user_id, req.name.trim(), &scopes)
        .await
        .map_err(ApiError)?;
    Ok(Json(CreateApiKeyResp {
        plaintext_key,
        id: row.id,
        name: row.name,
        key_prefix: row.key_prefix,
    }))
}

pub async fn list_api_keys(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
) -> ApiResult<Json<Vec<ApiKeyRow>>> {
    let rows = state
        .db
        .list_api_keys(&user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(rows))
}

pub async fn revoke_api_key(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    state
        .db
        .revoke_api_key(&id, &user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({ "revoked": true, "id": id })))
}
