use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal, extract_header_str};
use ar_core::{ArError, AssetRecord, Permission, sha256_hex};
use ar_database::assets::UploadSessionRow;
use ar_storage::{sign_asset_download, validate_upload_signature, verify_asset_download};
use ar_worker::persist_asset_bytes;
use axum::Json;
use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use utoipa::ToSchema;

#[derive(Debug, Deserialize, ToSchema)]
pub struct InitUploadReq {
    pub project_id: Option<String>,
    pub filename: String,
    pub asset_kind: String,
    pub mime_type: Option<String>,
    pub expected_bytes: i64,
    pub chunk_size: Option<i64>,
    pub sha256_expected: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DownloadQuery {
    pub exp: Option<i64>,
    pub sig: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AssetDetailResp {
    pub asset: AssetRecord,
    pub signed_download_url: String,
    pub expires_at_unix: i64,
}

fn check_size_limit(
    cfg: &ar_core::PlatformConfig,
    asset_kind: &str,
    len: usize,
) -> Result<(), ApiError> {
    let limit = if asset_kind == "video" {
        cfg.max_video_upload_bytes
    } else {
        cfg.max_model_upload_bytes
    };
    if len > limit {
        return Err(ApiError(ArError::PayloadTooLarge(format!(
            "upload ({len} bytes) exceeds limit ({limit} bytes) for {asset_kind}"
        ))));
    }
    Ok(())
}

pub async fn upload_multipart(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    mut multipart: Multipart,
) -> ApiResult<Json<AssetDetailResp>> {
    user.require_permission(Permission::AssetsWrite)?;
    let mut project_id: Option<String> = None;
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError(ArError::Validation(format!("multipart error: {e}"))))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "project_id" {
            let txt = field
                .text()
                .await
                .map_err(|e| ApiError(ArError::Validation(e.to_string())))?;
            if !txt.trim().is_empty() {
                project_id = Some(txt.trim().to_string());
            }
        } else if name == "file" {
            file_name = field.file_name().map(|s| s.to_string());
            let bytes = field.bytes().await.map_err(|e| {
                ApiError(ArError::PayloadTooLarge(format!("upload read failed: {e}")))
            })?;
            file_bytes = Some(bytes.to_vec());
        }
    }

    let filename = file_name
        .ok_or_else(|| ApiError(ArError::Validation("missing multipart 'file' field".into())))?;
    let data =
        file_bytes.ok_or_else(|| ApiError(ArError::Validation("empty file payload".into())))?;

    if let Some(pid) = project_id.as_deref() {
        let _ = state
            .db
            .get_project_for_user(pid, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?;
    }

    let (asset_kind, mime_type) = validate_upload_signature(&filename, &data).map_err(ApiError)?;
    check_size_limit(&state.cfg, asset_kind, data.len())?;
    state
        .scanner
        .scan_bytes(&filename, &data)
        .await
        .map_err(ApiError)?;

    let asset = persist_asset_bytes(
        &state.db,
        &state.storage,
        &user.user_id,
        project_id.as_deref(),
        &filename,
        asset_kind,
        mime_type,
        data,
    )
    .await
    .map_err(ApiError)?;
    state.metrics.uploads_total.fetch_add(1, Ordering::Relaxed);

    build_asset_detail(&state, asset)
}

pub async fn init_resumable_upload(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<InitUploadReq>,
) -> ApiResult<Json<UploadSessionRow>> {
    user.require_permission(Permission::AssetsWrite)?;
    check_size_limit(
        &state.cfg,
        &req.asset_kind,
        req.expected_bytes.max(0) as usize,
    )?;
    if let Some(pid) = req.project_id.as_deref() {
        let _ = state
            .db
            .get_project_for_user(pid, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?;
    }
    let session = state
        .db
        .create_upload_session(
            &user.user_id,
            req.project_id.as_deref(),
            &req.filename,
            &req.asset_kind,
            req.mime_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
            req.expected_bytes,
            req.chunk_size.unwrap_or(5_242_880).max(1024),
            req.sha256_expected.as_deref(),
        )
        .await
        .map_err(ApiError)?;
    Ok(Json(session))
}

pub async fn upload_chunk(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path((upload_id, chunk_index)): Path<(String, usize)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<UploadSessionRow>> {
    user.require_permission(Permission::AssetsWrite)?;
    let session = state
        .db
        .get_upload_session(&upload_id, &user.user_id)
        .await
        .map_err(ApiError)?;
    if session.status == "completed" {
        return Err(ApiError(ArError::Conflict(
            "upload session already completed".into(),
        )));
    }
    let chunk_key = format!("uploads/{upload_id}/part_{chunk_index:06}");
    state
        .storage
        .put_bytes(&chunk_key, body.clone())
        .await
        .map_err(ApiError)?;
    let updated = state
        .db
        .mark_upload_chunk(&upload_id, &user.user_id, chunk_index, body.len() as i64)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

pub async fn complete_resumable_upload(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(upload_id): Path<String>,
) -> ApiResult<Json<AssetDetailResp>> {
    user.require_permission(Permission::AssetsWrite)?;
    let session = state
        .db
        .get_upload_session(&upload_id, &user.user_id)
        .await
        .map_err(ApiError)?;
    if session.completed_chunks.is_empty() {
        return Err(ApiError(ArError::Validation(
            "no upload chunks received".into(),
        )));
    }

    let mut combined = Vec::with_capacity(session.received_bytes.max(0) as usize);
    for idx in &session.completed_chunks {
        let key = format!("uploads/{upload_id}/part_{idx:06}");
        let part = state.storage.get_bytes(&key).await.map_err(ApiError)?;
        combined.extend_from_slice(&part);
    }

    if let Some(expected_sha) = session.sha256_expected.as_deref()
        && sha256_hex(&combined) != expected_sha.to_lowercase()
    {
        return Err(ApiError(ArError::Validation(
            "assembled chunk SHA-256 mismatch".into(),
        )));
    }

    let (kind, mime) = validate_upload_signature(&session.filename, &combined).map_err(ApiError)?;
    check_size_limit(&state.cfg, kind, combined.len())?;
    state
        .scanner
        .scan_bytes(&session.filename, &combined)
        .await
        .map_err(ApiError)?;

    let asset = persist_asset_bytes(
        &state.db,
        &state.storage,
        &user.user_id,
        session.project_id.as_deref(),
        &session.filename,
        kind,
        mime,
        combined,
    )
    .await
    .map_err(ApiError)?;

    state
        .db
        .complete_upload_session(&upload_id, &user.user_id, &asset.id)
        .await
        .map_err(ApiError)?;
    for idx in &session.completed_chunks {
        let _ = state
            .storage
            .delete(&format!("uploads/{upload_id}/part_{idx:06}"))
            .await;
    }
    state.metrics.uploads_total.fetch_add(1, Ordering::Relaxed);
    build_asset_detail(&state, asset)
}

pub async fn get_asset(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<AssetDetailResp>> {
    user.require_permission(Permission::AssetsRead)?;
    let asset = state
        .db
        .get_asset_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    build_asset_detail(&state, asset)
}

pub async fn download_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DownloadQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let asset = if let (Some(exp), Some(sig)) = (q.exp, q.sig.as_deref()) {
        verify_asset_download(
            &state.cfg.signed_url_secret,
            &id,
            exp,
            sig,
            chrono::Utc::now().timestamp(),
        )
        .map_err(ApiError)?;
        state.db.get_asset_internal(&id).await.map_err(ApiError)?
    } else {
        let auth_hdr = extract_header_str(&headers, "authorization");
        let api_key_hdr = extract_header_str(&headers, "x-api-key");
        let user = state
            .auth
            .authenticate_header(auth_hdr, api_key_hdr)
            .await
            .map_err(ApiError)?;
        user.require_permission(Permission::AssetsRead)?;
        state
            .db
            .get_asset_for_user(&id, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?
    };

    let data = state
        .storage
        .get_bytes(&asset.storage_key)
        .await
        .map_err(ApiError)?;
    let safe_name: String = asset
        .filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();

    let mut resp = (StatusCode::OK, Body::from(data)).into_response();
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&asset.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("inline; filename=\"{safe_name}\""))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    Ok(resp)
}

pub async fn delete_asset(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    user.require_permission(Permission::AssetsWrite)?;
    let asset = state
        .db
        .delete_asset_for_owner(&id, &user.user_id)
        .await
        .map_err(ApiError)?;
    if state
        .db
        .count_storage_key_refs(&asset.storage_key)
        .await
        .unwrap_or(1)
        == 0
    {
        let _ = state.storage.delete(&asset.storage_key).await;
    }
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

pub fn build_signed_asset_url(
    cfg: &ar_core::PlatformConfig,
    asset_id: &str,
    ttl_secs: i64,
) -> ApiResult<(String, i64)> {
    let exp = chrono::Utc::now().timestamp() + ttl_secs;
    let sig = sign_asset_download(&cfg.signed_url_secret, asset_id, exp).map_err(ApiError)?;
    Ok((
        format!(
            "{}/api/v1/assets/{asset_id}/download?exp={exp}&sig={sig}",
            cfg.public_base_url.trim_end_matches('/')
        ),
        exp,
    ))
}

fn build_asset_detail(state: &AppState, asset: AssetRecord) -> ApiResult<Json<AssetDetailResp>> {
    let (url, exp) = build_signed_asset_url(&state.cfg, &asset.id, 3600)?;
    Ok(Json(AssetDetailResp {
        asset,
        signed_download_url: url,
        expires_at_unix: exp,
    }))
}
