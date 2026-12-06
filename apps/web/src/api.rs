use ar_core::{
    ArExperienceRecord, FeatureParityEntry, GenerationJobRecord, ProjectRecord, QrCodeRecord,
    UserSummary,
};
use gloo::net::http::Request;
use gloo::storage::{LocalStorage, Storage};
use serde::{Deserialize, Serialize};
use web_sys::{File, FormData};

const TOKEN_KEY: &str = "ar_access_token";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponseDto {
    pub access_token: String,
    pub refresh_token: String,
    pub csrf_token: String,
    pub expires_in_secs: i64,
    pub user: UserSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetDetailDto {
    pub asset: ar_core::AssetRecord,
    pub signed_download_url: String,
    pub expires_at_unix: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDetailDto {
    pub project: ProjectRecord,
    pub assets: Vec<ar_core::AssetRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobStatusDto {
    pub job: GenerationJobRecord,
    pub events: Vec<ar_core::JobEventRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QrDetailDto {
    pub qr_code: QrCodeRecord,
    pub svg_url: String,
    pub png_url: String,
    pub module_count: Option<usize>,
    pub verified_decode_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsFacet {
    pub label: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyCountDto {
    pub date: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsSummaryDto {
    pub experience_id: String,
    pub total_scans: i64,
    pub total_ar_launches: i64,
    pub daily_series: Vec<DailyCountDto>,
    pub os_breakdown: Vec<AnalyticsFacet>,
    pub browser_breakdown: Vec<AnalyticsFacet>,
    pub event_breakdown: Vec<AnalyticsFacet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyDto {
    pub id: String,
    pub owner_id: String,
    pub name: String,
    pub key_prefix: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminOverviewDto {
    pub uptime_secs: i64,
    pub counts: serde_json::Value,
    pub models_verified: usize,
    pub models_total: usize,
}

pub fn get_stored_token() -> Option<String> {
    LocalStorage::get::<String>(TOKEN_KEY)
        .ok()
        .filter(|t| !t.is_empty())
}

pub fn set_stored_token(tok: Option<&str>) {
    match tok {
        Some(t) => {
            let _ = LocalStorage::set(TOKEN_KEY, t);
        }
        None => {
            LocalStorage::delete(TOKEN_KEY);
        }
    }
}

pub fn get_theme() -> String {
    LocalStorage::get::<String>("ar_theme").unwrap_or_else(|_| "dark".to_string())
}

pub fn set_theme(theme: &str) {
    let _ = LocalStorage::set("ar_theme", theme);
    if let Some(doc) = web_sys::window().and_then(|w| w.document())
        && let Some(root) = doc.document_element()
    {
        let _ = root.set_attribute("data-theme", theme);
    }
}

fn auth_req_builder(method: &str, url: &str) -> Result<gloo::net::http::RequestBuilder, String> {
    let mut b = match method {
        "GET" => Request::get(url),
        "POST" => Request::post(url),
        "PUT" => Request::put(url),
        "PATCH" => Request::patch(url),
        "DELETE" => Request::delete(url),
        other => return Err(format!("unsupported method {other}")),
    };
    if let Some(tok) = get_stored_token() {
        b = b.header("Authorization", &format!("Bearer {tok}"));
    }
    Ok(b)
}

async fn parse_json_response<T: for<'de> Deserialize<'de>>(
    resp: gloo::net::http::Response,
) -> Result<T, String> {
    let status = resp.status();
    let txt = resp.text().await.map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(format!("HTTP {status}: {txt}"));
    }
    serde_json::from_str::<T>(&txt).map_err(|e| format!("JSON decode failed: {e}"))
}

pub async fn register_user(
    email: &str,
    username: &str,
    password: &str,
) -> Result<AuthResponseDto, String> {
    let body = serde_json::json!({
        "email": email,
        "username": username,
        "password": password,
        "display_name": username
    });
    let resp = Request::post("/api/v1/auth/register")
        .json(&body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let parsed: AuthResponseDto = parse_json_response(resp).await?;
    set_stored_token(Some(&parsed.access_token));
    Ok(parsed)
}

pub async fn login_user(email: &str, password: &str) -> Result<AuthResponseDto, String> {
    let body = serde_json::json!({ "email": email, "password": password });
    let resp = Request::post("/api/v1/auth/login")
        .json(&body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let parsed: AuthResponseDto = parse_json_response(resp).await?;
    set_stored_token(Some(&parsed.access_token));
    Ok(parsed)
}

pub async fn fetch_me() -> Result<UserSummary, String> {
    let resp = auth_req_builder("GET", "/api/v1/auth/me")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn update_display_name(display_name: &str) -> Result<UserSummary, String> {
    let resp = auth_req_builder("PATCH", "/api/v1/auth/me")?
        .json(&serde_json::json!({ "display_name": display_name }))
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn list_projects() -> Result<Vec<ProjectRecord>, String> {
    let resp = auth_req_builder("GET", "/api/v1/projects")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn create_project(name: &str, description: &str) -> Result<ProjectRecord, String> {
    let resp = auth_req_builder("POST", "/api/v1/projects")?
        .json(&serde_json::json!({ "name": name, "description": description, "visibility": "private" }))
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn get_project_detail(id: &str) -> Result<ProjectDetailDto, String> {
    let resp = auth_req_builder("GET", &format!("/api/v1/projects/{id}"))?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn share_project(
    project_id: &str,
    member_email: &str,
) -> Result<serde_json::Value, String> {
    let resp = auth_req_builder("POST", &format!("/api/v1/projects/{project_id}/share"))?
        .json(&serde_json::json!({ "member_email": member_email, "visibility": "team" }))
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn upload_file(project_id: Option<&str>, file: &File) -> Result<AssetDetailDto, String> {
    let fd = FormData::new().map_err(|e| format!("{e:?}"))?;
    if let Some(pid) = project_id
        && !pid.is_empty()
    {
        fd.append_with_str("project_id", pid)
            .map_err(|e| format!("{e:?}"))?;
    }
    fd.append_with_blob("file", file)
        .map_err(|e| format!("{e:?}"))?;
    let resp = auth_req_builder("POST", "/api/v1/assets/upload")?
        .body(fd)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn enqueue_generation(
    endpoint: &str,
    payload: serde_json::Value,
) -> Result<GenerationJobRecord, String> {
    let resp = auth_req_builder("POST", endpoint)?
        .json(&payload)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_job(id: &str) -> Result<JobStatusDto, String> {
    let resp = auth_req_builder("GET", &format!("/api/v1/jobs/{id}"))?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_asset_detail(id: &str) -> Result<AssetDetailDto, String> {
    let resp = auth_req_builder("GET", &format!("/api/v1/assets/{id}"))?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_asset_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut b = Request::get(url);
    if let Some(tok) = get_stored_token() {
        b = b.header("Authorization", &format!("Bearer {tok}"));
    }
    let resp = b.send().await.map_err(|e| e.to_string())?;
    if resp.status() >= 400 {
        return Err(format!("download failed HTTP {}", resp.status()));
    }
    resp.binary().await.map_err(|e| e.to_string())
}

pub async fn list_experiences() -> Result<Vec<ArExperienceRecord>, String> {
    let resp = auth_req_builder("GET", "/api/v1/experiences")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn create_experience(
    project_id: &str,
    title: &str,
    experience_type: &str,
    primary_asset_id: Option<&str>,
    usdz_asset_id: Option<&str>,
) -> Result<ArExperienceRecord, String> {
    let body = serde_json::json!({
        "project_id": project_id,
        "title": title,
        "experience_type": experience_type,
        "primary_asset_id": primary_asset_id,
        "usdz_asset_id": usdz_asset_id
    });
    let resp = auth_req_builder("POST", "/api/v1/experiences")?
        .json(&body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn publish_experience(id: &str) -> Result<ArExperienceRecord, String> {
    let resp = auth_req_builder("POST", &format!("/api/v1/experiences/{id}/publish"))?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn update_experience_live_data(
    id: &str,
    data: serde_json::Value,
) -> Result<ArExperienceRecord, String> {
    let resp = auth_req_builder("PUT", &format!("/api/v1/experiences/{id}/live-data"))?
        .json(&data)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn create_qr_code(
    experience_id: &str,
    ec_level: &str,
    fg_color: &str,
    bg_color: &str,
) -> Result<QrDetailDto, String> {
    let body = serde_json::json!({
        "experience_id": experience_id,
        "ec_level": ec_level,
        "fg_color": fg_color,
        "bg_color": bg_color
    });
    let resp = auth_req_builder("POST", "/api/v1/qrcodes")?
        .json(&body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_analytics(experience_id: &str) -> Result<AnalyticsSummaryDto, String> {
    let resp = auth_req_builder(
        "GET",
        &format!("/api/v1/analytics/experiences/{experience_id}"),
    )?
    .send()
    .await
    .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn list_api_keys() -> Result<Vec<ApiKeyDto>, String> {
    let resp = auth_req_builder("GET", "/api/v1/auth/api-keys")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn create_api_key(name: &str) -> Result<serde_json::Value, String> {
    let resp = auth_req_builder("POST", "/api/v1/auth/api-keys")?
        .json(&serde_json::json!({ "name": name }))
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_features() -> Result<Vec<FeatureParityEntry>, String> {
    let resp = auth_req_builder("GET", "/api/v1/admin/features")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}

pub async fn fetch_admin_overview() -> Result<AdminOverviewDto, String> {
    let resp = auth_req_builder("GET", "/api/v1/admin/overview")?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse_json_response(resp).await
}
