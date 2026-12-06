use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal};
use ar_core::{ArError, Permission, QrCodeRecord};
use ar_qrcode::{QrEcLevel, QrRenderOptions, decode_qr_png, generate_qr_code};
use ar_worker::persist_asset_bytes;
use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct CreateQrReq {
    pub experience_id: String,
    pub ec_level: Option<String>,
    pub fg_color: Option<String>,
    pub bg_color: Option<String>,
    pub logo_asset_id: Option<String>,
    pub module_px: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct QrDetailResp {
    pub qr_code: QrCodeRecord,
    pub svg_url: String,
    pub png_url: String,
    pub module_count: Option<usize>,
    pub verified_decode_url: Option<String>,
}

pub async fn create_qr_code(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Json(req): Json<CreateQrReq>,
) -> ApiResult<Json<QrDetailResp>> {
    user.require_permission(Permission::ExperiencesWrite)?;
    let exp = state
        .db
        .get_experience_for_user(&req.experience_id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;

    let target_url = format!(
        "{}/ar/{}",
        state.cfg.public_base_url.trim_end_matches('/'),
        exp.id
    );
    let fg_hex = req.fg_color.unwrap_or_else(|| "#0F172A".to_string());
    let bg_hex = req.bg_color.unwrap_or_else(|| "#FFFFFF".to_string());
    let ec_level = req
        .ec_level
        .as_deref()
        .map(QrEcLevel::parse)
        .unwrap_or(QrEcLevel::H);

    let logo_png_bytes = if let Some(lid) = req.logo_asset_id.as_deref() {
        let asset = state
            .db
            .get_asset_for_user(lid, &user.user_id, user.is_admin())
            .await
            .map_err(ApiError)?;
        Some(
            state
                .storage
                .get_bytes(&asset.storage_key)
                .await
                .map_err(ApiError)?
                .to_vec(),
        )
    } else {
        None
    };

    let opts = QrRenderOptions {
        ec_level,
        fg_hex: fg_hex.clone(),
        bg_hex: bg_hex.clone(),
        module_px: req.module_px.unwrap_or(10),
        quiet_zone_modules: 4,
        logo_png_bytes,
    };

    let generated = generate_qr_code(&target_url, &opts).map_err(ApiError)?;
    let decoded = decode_qr_png(&generated.png_bytes).map_err(ApiError)?;

    let svg_asset = persist_asset_bytes(
        &state.db,
        &state.storage,
        &user.user_id,
        Some(&exp.project_id),
        &format!("qr_{}.svg", exp.short_slug),
        "vector",
        "image/svg+xml",
        generated.svg.into_bytes(),
    )
    .await
    .map_err(ApiError)?;

    let png_asset = persist_asset_bytes(
        &state.db,
        &state.storage,
        &user.user_id,
        Some(&exp.project_id),
        &format!("qr_{}.png", exp.short_slug),
        "image",
        "image/png",
        generated.png_bytes,
    )
    .await
    .map_err(ApiError)?;

    let qr = state
        .db
        .create_qr_code(
            &exp.id,
            &user.user_id,
            &target_url,
            ec_level.as_str(),
            &fg_hex,
            &bg_hex,
            req.logo_asset_id.as_deref(),
            Some(&svg_asset.id),
            Some(&png_asset.id),
        )
        .await
        .map_err(ApiError)?;

    let base = state.cfg.public_base_url.trim_end_matches('/');
    Ok(Json(QrDetailResp {
        svg_url: format!("{base}/api/v1/qrcodes/{}/svg", qr.id),
        png_url: format!("{base}/api/v1/qrcodes/{}/png", qr.id),
        module_count: Some(generated.module_count),
        verified_decode_url: Some(decoded),
        qr_code: qr,
    }))
}

pub async fn get_qr_code(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<QrDetailResp>> {
    user.require_permission(Permission::ExperiencesRead)?;
    let qr = state
        .db
        .get_qr_code(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let base = state.cfg.public_base_url.trim_end_matches('/');
    Ok(Json(QrDetailResp {
        svg_url: format!("{base}/api/v1/qrcodes/{}/svg", qr.id),
        png_url: format!("{base}/api/v1/qrcodes/{}/png", qr.id),
        module_count: None,
        verified_decode_url: None,
        qr_code: qr,
    }))
}

pub async fn download_qr_svg(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    user.require_permission(Permission::ExperiencesRead)?;
    let qr = state
        .db
        .get_qr_code(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let aid = qr
        .svg_asset_id
        .ok_or_else(|| ApiError(ArError::NotFound("QR SVG asset missing".into())))?;
    let asset = state
        .db
        .get_asset_for_user(&aid, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let data = state
        .storage
        .get_bytes(&asset.storage_key)
        .await
        .map_err(ApiError)?;
    let mut resp = (StatusCode::OK, Body::from(data)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

pub async fn download_qr_png(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    user.require_permission(Permission::ExperiencesRead)?;
    let qr = state
        .db
        .get_qr_code(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let aid = qr
        .png_asset_id
        .ok_or_else(|| ApiError(ArError::NotFound("QR PNG asset missing".into())))?;
    let asset = state
        .db
        .get_asset_for_user(&aid, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let data = state
        .storage
        .get_bytes(&asset.storage_key)
        .await
        .map_err(ApiError)?;
    let mut resp = (StatusCode::OK, Body::from(data)).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}
