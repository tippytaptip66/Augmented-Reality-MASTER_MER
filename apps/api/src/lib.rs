pub mod openapi;
pub mod routes;
pub mod state;

use crate::openapi::ApiDoc;
use crate::state::AppState;
use ar_auth::AuthService;
use ar_core::PlatformConfig;
use ar_database::Database;
use ar_inference::ModelRegistry;
use ar_jobs::JobBroker;
use ar_storage::{DefaultNoopScanner, build_storage};
use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse};
use axum::routing::{delete, get, post, put};
use chrono::Utc;
use dashmap::DashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;

pub async fn build_state(cfg: PlatformConfig, db: Database) -> anyhow::Result<AppState> {
    let storage = build_storage(&cfg)?;
    let scanner = Arc::new(DefaultNoopScanner);
    let auth = AuthService::new(
        db.clone(),
        cfg.jwt_secret.clone(),
        cfg.access_token_ttl_secs,
        cfg.refresh_token_ttl_secs,
    );
    let jobs = JobBroker::new(db.clone(), &cfg);
    let registry = Arc::new(
        ModelRegistry::load_from_dir(&cfg.models_dir, cfg.allow_unverified_models).unwrap_or_else(
            |_| ModelRegistry::load_from_dir(".", true).expect("fallback empty registry"),
        ),
    );

    Ok(AppState {
        cfg,
        db,
        storage,
        scanner,
        auth,
        jobs,
        registry,
        rate_limiter: Arc::new(DashMap::new()),
        metrics: Default::default(),
        started_at: Utc::now(),
    })
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    state
        .metrics
        .http_requests_total
        .fetch_add(1, Ordering::Relaxed);
    Json(serde_json::json!({
        "status": "ok",
        "service": "ar-api",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": (Utc::now() - state.started_at).num_seconds()
    }))
}

async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    match state.db.health_check().await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ready": true, "database": "ok" })),
        ),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "ready": false, "error": e.to_string() })),
        ),
    }
}

async fn metrics_endpoint(State(state): State<AppState>) -> impl IntoResponse {
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render_prometheus(),
    )
}

async fn openapi_json() -> impl IntoResponse {
    Json(ApiDoc::openapi())
}

async fn docs_html() -> Html<&'static str> {
    Html(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>AR Platform API Docs</title>
<style>body{font-family:system-ui,sans-serif;background:#090d16;color:#e2e8f0;margin:0;padding:24px}h1{margin-top:0}pre{background:#020617;border:1px solid #1e293b;border-radius:10px;padding:16px;overflow:auto;font-size:12px}a{color:#60a5fa}</style></head>
<body><h1>AR Platform OpenAPI 3.1 Reference</h1><p>Specification JSON: <a href="/api/v1/openapi.json">/api/v1/openapi.json</a></p><pre id="spec">Loading OpenAPI specification...</pre>
<script>fetch('/api/v1/openapi.json').then(r=>r.json()).then(d=>{document.getElementById('spec').textContent=JSON.stringify(d,null,2);});</script></body></html>"#,
    )
}

pub fn build_app_router(state: AppState) -> Router {
    let body_limit = state.cfg.max_video_upload_bytes.max(64 * 1024 * 1024);

    let cors = if state.cfg.cors_allowed_origins.iter().any(|o| o == "*") {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PATCH,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers(Any)
    } else {
        let origins: Vec<HeaderValue> = state
            .cfg
            .cors_allowed_origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect();
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PATCH,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers([
                header::AUTHORIZATION,
                header::CONTENT_TYPE,
                header::HeaderName::from_static("x-api-key"),
                header::HeaderName::from_static("idempotency-key"),
                header::HeaderName::from_static("x-ar-access-code"),
            ])
    };

    let api_v1 = Router::new()
        .route("/openapi.json", get(openapi_json))
        // Auth & API keys
        .route("/auth/register", post(routes::auth::register))
        .route("/auth/login", post(routes::auth::login))
        .route("/auth/refresh", post(routes::auth::refresh))
        .route("/auth/logout", post(routes::auth::logout))
        .route(
            "/auth/me",
            get(routes::auth::me).patch(routes::auth::update_me),
        )
        .route(
            "/auth/api-keys",
            get(routes::auth::list_api_keys).post(routes::auth::create_api_key),
        )
        .route("/auth/api-keys/{id}", delete(routes::auth::revoke_api_key))
        // Projects
        .route(
            "/projects",
            get(routes::projects::list_projects).post(routes::projects::create_project),
        )
        .route(
            "/projects/{id}",
            get(routes::projects::get_project)
                .patch(routes::projects::update_project)
                .delete(routes::projects::delete_project),
        )
        .route(
            "/projects/{id}/share",
            post(routes::projects::share_project),
        )
        // Assets & Resumable Uploads
        .route("/assets/upload", post(routes::assets::upload_multipart))
        .route(
            "/assets/uploads/init",
            post(routes::assets::init_resumable_upload),
        )
        .route(
            "/assets/uploads/{id}/chunk/{index}",
            put(routes::assets::upload_chunk),
        )
        .route(
            "/assets/uploads/{id}/complete",
            post(routes::assets::complete_resumable_upload),
        )
        .route(
            "/assets/{id}",
            get(routes::assets::get_asset).delete(routes::assets::delete_asset),
        )
        .route("/assets/{id}/download", get(routes::assets::download_asset))
        // Generation & Processing Jobs
        .route("/generate/image-to-3d", post(routes::generate::image_to_3d))
        .route(
            "/generate/photogrammetry",
            post(routes::generate::photogrammetry),
        )
        .route("/generate/video-to-3d", post(routes::generate::video_to_3d))
        .route(
            "/generate/gaussian-splat",
            post(routes::generate::gaussian_splat),
        )
        .route("/generate/text", post(routes::generate::ar_text))
        .route("/generate/logo", post(routes::generate::ar_logo))
        .route("/generate/photo", post(routes::generate::ar_photo))
        .route("/generate/portal", post(routes::generate::ar_portal))
        .route(
            "/generate/face-filter",
            post(routes::generate::ar_face_filter),
        )
        .route(
            "/models/{id}/optimize",
            post(routes::generate::optimize_model),
        )
        .route(
            "/models/{id}/convert",
            post(routes::generate::convert_model),
        )
        .route("/ai/analyze-image", post(routes::generate::analyze_image))
        // Jobs & Live Events
        .route("/jobs/{id}", get(routes::jobs::get_job))
        .route("/jobs/{id}/events", get(routes::jobs::stream_job_sse))
        .route("/jobs/{id}/ws", get(routes::jobs::stream_job_ws))
        .route("/jobs/{id}/cancel", post(routes::jobs::cancel_job))
        // Experiences
        .route(
            "/experiences",
            get(routes::experiences::list_experiences).post(routes::experiences::create_experience),
        )
        .route(
            "/experiences/{id}",
            get(routes::experiences::get_experience).patch(routes::experiences::update_experience),
        )
        .route(
            "/experiences/{id}/live-data",
            put(routes::experiences::update_live_data),
        )
        .route(
            "/experiences/{id}/publish",
            post(routes::experiences::publish_experience),
        )
        // QR Codes
        .route("/qrcodes", post(routes::qrcodes::create_qr_code))
        .route("/qrcodes/{id}", get(routes::qrcodes::get_qr_code))
        .route("/qrcodes/{id}/svg", get(routes::qrcodes::download_qr_svg))
        .route("/qrcodes/{id}/png", get(routes::qrcodes::download_qr_png))
        // Analytics
        .route("/analytics/events", post(routes::analytics::post_event))
        .route(
            "/analytics/experiences/{id}",
            get(routes::analytics::get_experience_analytics),
        )
        .route(
            "/analytics/experiences/{id}/export",
            get(routes::analytics::export_experience_analytics),
        )
        // Public AR descriptor
        .route(
            "/public/ar/{id}",
            get(routes::public_ar::get_public_ar_json),
        )
        .route(
            "/public/ar/{id}/unlock",
            post(routes::public_ar::unlock_public_ar),
        )
        // Admin & Diagnostics
        .route("/admin/overview", get(routes::admin::overview))
        .route("/admin/models", get(routes::admin::models))
        .route("/admin/features", get(routes::admin::features))
        .route("/admin/audit-logs", get(routes::admin::audit_logs))
        .route(
            "/admin/maintenance/purge",
            post(routes::admin::run_maintenance_purge),
        );

    let mut router = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics_endpoint))
        .route("/docs", get(docs_html))
        .route("/s/{slug}", get(routes::public_ar::resolve_short_slug))
        .route("/ar/{id}", get(routes::public_ar::render_public_ar_page))
        .nest("/api/v1", api_v1);

    let web_dist = Path::new("apps/web/dist");
    if web_dist.exists() {
        let index = web_dist.join("index.html");
        router = router.fallback_service(ServeDir::new(web_dist).fallback(ServeFile::new(index)));
    }

    router
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(cors)
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
