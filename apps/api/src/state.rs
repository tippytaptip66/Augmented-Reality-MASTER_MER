use ar_auth::{AuthService, AuthenticatedPrincipal};
use ar_core::error::{ApiErrorBody, ApiErrorEnvelope};
use ar_core::{ArError, PlatformConfig};
use ar_database::Database;
use ar_inference::ModelRegistry;
use ar_jobs::JobBroker;
use ar_storage::{MalwareScanner, StorageBackend};
use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone)]
pub struct AppMetrics {
    pub http_requests_total: Arc<AtomicU64>,
    pub jobs_enqueued_total: Arc<AtomicU64>,
    pub uploads_total: Arc<AtomicU64>,
    pub ar_views_total: Arc<AtomicU64>,
    pub errors_total: Arc<AtomicU64>,
}

impl Default for AppMetrics {
    fn default() -> Self {
        Self {
            http_requests_total: Arc::new(AtomicU64::new(0)),
            jobs_enqueued_total: Arc::new(AtomicU64::new(0)),
            uploads_total: Arc::new(AtomicU64::new(0)),
            ar_views_total: Arc::new(AtomicU64::new(0)),
            errors_total: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl AppMetrics {
    pub fn render_prometheus(&self) -> String {
        format!(
            "# HELP ar_http_requests_total Total HTTP requests handled\n\
             # TYPE ar_http_requests_total counter\n\
             ar_http_requests_total {}\n\
             # HELP ar_jobs_enqueued_total Total generation jobs enqueued\n\
             # TYPE ar_jobs_enqueued_total counter\n\
             ar_jobs_enqueued_total {}\n\
             # HELP ar_uploads_total Total assets uploaded\n\
             # TYPE ar_uploads_total counter\n\
             ar_uploads_total {}\n\
             # HELP ar_public_views_total Total public AR views served\n\
             # TYPE ar_public_views_total counter\n\
             ar_public_views_total {}\n\
             # HELP ar_errors_total Total API error responses\n\
             # TYPE ar_errors_total counter\n\
             ar_errors_total {}\n",
            self.http_requests_total.load(Ordering::Relaxed),
            self.jobs_enqueued_total.load(Ordering::Relaxed),
            self.uploads_total.load(Ordering::Relaxed),
            self.ar_views_total.load(Ordering::Relaxed),
            self.errors_total.load(Ordering::Relaxed),
        )
    }
}

#[derive(Clone)]
pub struct AppState {
    pub cfg: PlatformConfig,
    pub db: Database,
    pub storage: Arc<dyn StorageBackend>,
    pub scanner: Arc<dyn MalwareScanner>,
    pub auth: AuthService,
    pub jobs: JobBroker,
    pub registry: Arc<ModelRegistry>,
    pub rate_limiter: Arc<DashMap<String, (u32, i64)>>,
    pub metrics: AppMetrics,
    pub started_at: DateTime<Utc>,
}

impl AppState {
    pub fn enforce_rate_limit(&self, bucket: &str, max_per_minute: u32) -> Result<(), ApiError> {
        let now_min = Utc::now().timestamp() / 60;
        let mut entry = self
            .rate_limiter
            .entry(bucket.to_string())
            .or_insert((0, now_min));
        if entry.1 != now_min {
            *entry = (1, now_min);
            return Ok(());
        }
        entry.0 += 1;
        if entry.0 > max_per_minute {
            return Err(ApiError(ArError::RateLimited));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ApiError(pub ArError);

impl From<ArError> for ApiError {
    fn from(value: ArError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.http_status_code())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = ApiErrorEnvelope {
            error: ApiErrorBody {
                code: self.0.error_code().to_string(),
                message: self.0.to_string(),
                request_id: None,
            },
        };
        (status, Json(body)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub struct AuthPrincipal(pub AuthenticatedPrincipal);

impl FromRequestParts<AppState> for AuthPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth_hdr = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        let api_key_hdr = parts.headers.get("x-api-key").and_then(|v| v.to_str().ok());

        let principal = state
            .auth
            .authenticate_header(auth_hdr, api_key_hdr)
            .await
            .map_err(ApiError)?;
        Ok(AuthPrincipal(principal))
    }
}

pub fn extract_header_str<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

pub fn extract_client_ip(headers: &axum::http::HeaderMap) -> String {
    if let Some(xff) = extract_header_str(headers, "x-forwarded-for")
        && let Some(first) = xff.split(',').next()
    {
        return first.trim().to_string();
    }
    extract_header_str(headers, "x-real-ip")
        .unwrap_or("127.0.0.1")
        .to_string()
}
