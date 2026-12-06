use crate::routes::assets::build_signed_asset_url;
use crate::state::{ApiError, ApiResult, AppState, extract_client_ip, extract_header_str};
use ar_analytics::{record_scan, render_retargeting_tags};
use ar_auth::AuthService;
use ar_core::{ArError, ArExperienceRecord};
use ar_webxr::{DeviceArRouting, route_ar_delivery};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{Html, Redirect};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

#[derive(Debug, Deserialize)]
pub struct PublicQuery {
    pub code: Option<String>,
    pub qr: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UnlockReq {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct PublicArPayload {
    pub locked: bool,
    pub experience: Option<ArExperienceRecord>,
    pub glb_url: Option<String>,
    pub usdz_url: Option<String>,
    pub routing: Option<DeviceArRouting>,
    pub retargeting_html: Option<String>,
}

pub async fn resolve_short_slug(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Redirect> {
    let (exp, _) = state
        .db
        .resolve_public_experience(&slug)
        .await
        .map_err(ApiError)?;
    let ip = extract_client_ip(&headers);
    let ua = extract_header_str(&headers, "user-agent").unwrap_or("");
    let referrer = extract_header_str(&headers, "referer");
    let _ = record_scan(
        &state.db,
        &state.cfg.signed_url_secret,
        &exp.id,
        None,
        "qr_scan",
        ua,
        &ip,
        referrer,
    )
    .await;
    Ok(Redirect::to(&format!("/ar/{}", exp.id)))
}

async fn resolve_unlocked_experience(
    state: &AppState,
    id: &str,
    code: Option<&str>,
    headers: &HeaderMap,
) -> ApiResult<(
    ArExperienceRecord,
    Option<String>,
    Option<String>,
    DeviceArRouting,
)> {
    let (exp, pw_hash) = state
        .db
        .resolve_public_experience(id)
        .await
        .map_err(ApiError)?;
    if let Some(hash) = pw_hash {
        let candidate = code.or_else(|| extract_header_str(headers, "x-ar-access-code"));
        let ok = candidate
            .and_then(|c| AuthService::verify_password(c, &hash).ok())
            .unwrap_or(false);
        if !ok {
            return Err(ApiError(ArError::Unauthorized(
                "experience is password-protected".into(),
            )));
        }
    }

    let glb_url = if let Some(aid) = exp.primary_asset_id.as_deref() {
        Some(build_signed_asset_url(&state.cfg, aid, 3600)?.0)
    } else {
        None
    };
    let usdz_url = if let Some(aid) = exp.usdz_asset_id.as_deref() {
        Some(build_signed_asset_url(&state.cfg, aid, 3600)?.0)
    } else {
        None
    };

    let ua = extract_header_str(headers, "user-agent").unwrap_or("");
    let cta = exp
        .scene_config_json
        .get("cta_url")
        .and_then(|v| v.as_str());
    let routing = route_ar_delivery(
        ua,
        glb_url.as_deref(),
        usdz_url.as_deref(),
        &exp.title,
        cta,
        exp.experience_type == "splat",
    );

    Ok((exp, glb_url, usdz_url, routing))
}

pub async fn get_public_ar_json(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<PublicQuery>,
    headers: HeaderMap,
) -> ApiResult<Json<PublicArPayload>> {
    match resolve_unlocked_experience(&state, &id, q.code.as_deref(), &headers).await {
        Ok((exp, glb_url, usdz_url, routing)) => {
            let ip = extract_client_ip(&headers);
            let ua = extract_header_str(&headers, "user-agent").unwrap_or("");
            let referrer = extract_header_str(&headers, "referer");
            let _ = record_scan(
                &state.db,
                &state.cfg.signed_url_secret,
                &exp.id,
                q.qr.as_deref(),
                "viewer_open",
                ua,
                &ip,
                referrer,
            )
            .await;
            state.metrics.ar_views_total.fetch_add(1, Ordering::Relaxed);
            let retargeting_html = Some(render_retargeting_tags(&exp.retargeting_config_json));
            Ok(Json(PublicArPayload {
                locked: false,
                experience: Some(exp),
                glb_url,
                usdz_url,
                routing: Some(routing),
                retargeting_html,
            }))
        }
        Err(ApiError(ArError::Unauthorized(_))) => Ok(Json(PublicArPayload {
            locked: true,
            experience: None,
            glb_url: None,
            usdz_url: None,
            routing: None,
            retargeting_html: None,
        })),
        Err(e) => Err(e),
    }
}

pub async fn unlock_public_ar(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UnlockReq>,
) -> ApiResult<Json<PublicArPayload>> {
    let (exp, glb_url, usdz_url, routing) =
        resolve_unlocked_experience(&state, &id, Some(&req.password), &headers).await?;
    let retargeting_html = Some(render_retargeting_tags(&exp.retargeting_config_json));
    Ok(Json(PublicArPayload {
        locked: false,
        experience: Some(exp),
        glb_url,
        usdz_url,
        routing: Some(routing),
        retargeting_html,
    }))
}

pub async fn render_public_ar_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<PublicQuery>,
    headers: HeaderMap,
) -> ApiResult<Html<String>> {
    let (exp, glb_url, _usdz_url, routing) = match resolve_unlocked_experience(
        &state,
        &id,
        q.code.as_deref(),
        &headers,
    )
    .await
    {
        Ok(tup) => tup,
        Err(ApiError(ArError::Unauthorized(_))) => {
            return Ok(Html(format!(
                "<!doctype html><html><head><meta charset='utf-8'><meta name='viewport' content='width=device-width,initial-scale=1'><title>Protected AR Experience</title></head>\
                     <body style='font-family:system-ui;background:#0b1120;color:#e2e8f0;display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0'>\
                     <form method='get' action='/ar/{id}' style='background:#1e293b;padding:24px;border-radius:14px;max-width:360px;width:90%'>\
                     <h2 style='margin-top:0'>Access Code Required</h2>\
                     <input type='password' name='code' placeholder='Enter access code' required style='width:100%;padding:10px;border-radius:8px;border:1px solid #475569;margin-bottom:12px;box-sizing:border-box'/>\
                     <button type='submit' style='width:100%;padding:10px;border:0;border-radius:8px;background:#3b82f6;color:white;font-weight:600;cursor:pointer'>Unlock AR View</button>\
                     </form></body></html>"
            )));
        }
        Err(e) => return Err(e),
    };

    let ip = extract_client_ip(&headers);
    let ua = extract_header_str(&headers, "user-agent").unwrap_or("");
    let referrer = extract_header_str(&headers, "referer");
    let _ = record_scan(
        &state.db,
        &state.cfg.signed_url_secret,
        &exp.id,
        q.qr.as_deref(),
        "viewer_open",
        ua,
        &ip,
        referrer,
    )
    .await;
    state.metrics.ar_views_total.fetch_add(1, Ordering::Relaxed);

    let title_esc = html_escape(&exp.title);
    let quick_look_btn = routing
        .ios_quick_look_url
        .as_deref()
        .map(|u| {
            format!(
                "<a rel=\"ar\" href=\"{}\" class=\"btn btn-primary\" onclick=\"trackLaunch('ar_launch')\">Launch Apple AR Quick Look<img src=\"data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7\" alt=\"AR\" width=\"1\" height=\"1\" style=\"display:none\"/></a>",
                html_escape(u)
            )
        })
        .unwrap_or_default();
    let android_btn = routing
        .android_scene_viewer_intent
        .as_deref()
        .map(|u| {
            format!(
                "<a href=\"{}\" class=\"btn btn-accent\" onclick=\"trackLaunch('ar_launch')\">Launch Android AR Scene Viewer</a>",
                html_escape(u)
            )
        })
        .unwrap_or_default();
    let download_glb_btn = glb_url
        .as_deref()
        .map(|u| {
            format!(
                "<a href=\"{}\" class=\"btn btn-ghost\">Download 3D Asset</a>",
                html_escape(u)
            )
        })
        .unwrap_or_default();

    let live_data_json =
        serde_json::to_string(&exp.live_data_json).unwrap_or_else(|_| "{}".to_string());
    let retarget = render_retargeting_tags(&exp.retargeting_config_json);
    let asset_label = if glb_url.is_some() {
        "Signed Primary Asset Ready"
    } else {
        "No primary 3D asset bound yet"
    };

    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{title_esc} — AR Runtime</title>\n{retarget}\n\
         <style>body{{margin:0;background:#090d16;color:#f8fafc;font-family:system-ui,-apple-system,sans-serif;display:flex;flex-direction:column;min-height:100vh}}\
         header{{padding:16px 24px;border-bottom:1px solid #1e293b;display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}}\
         main{{flex:1;display:grid;grid-template-columns:1fr 340px;gap:16px;padding:16px}}@media(max-width:860px){{main{{grid-template-columns:1fr}}}}\
         .stage{{background:radial-gradient(circle at 50% 35%,#1e293b,#090d16);border:1px solid #334155;border-radius:16px;position:relative;min-height:420px;display:flex;flex-direction:column;justify-content:center;align-items:center;overflow:hidden}}\
         .panel{{background:#0f172a;border:1px solid #1e293b;border-radius:16px;padding:18px;display:flex;flex-direction:column;gap:12px}}\
         .btn{{display:inline-block;text-align:center;text-decoration:none;padding:11px 16px;border-radius:10px;font-weight:600;font-size:14px;cursor:pointer;border:1px solid #334155;color:#f8fafc;background:#1e293b}}\
         .btn-primary{{background:#2563eb;border-color:#3b82f6}}.btn-accent{{background:#059669;border-color:#10b981}}\
         .pill{{display:inline-block;padding:4px 10px;border-radius:999px;background:#1e293b;font-size:12px;color:#93c5fd}}\
         pre{{background:#020617;padding:10px;border-radius:8px;overflow:auto;font-size:12px;border:1px solid #1e293b}}</style>\n</head>\n\
         <body>\n<header><div><strong>{title_esc}</strong> <span class=\"pill\">{}</span></div><div class=\"pill\">{asset_label}</div></header>\n\
         <main>\n<div class=\"stage\"><canvas id=\"ar-stage\" width=\"720\" height=\"460\" style=\"max-width:100%;height:auto\"></canvas>\
         <p style=\"font-size:13px;color:#94a3b8;margin:8px 16px\">{} (Channel: {:?})</p></div>\n\
         <aside class=\"panel\">\n<h3 style=\"margin:0\">AR Launch Modes</h3>\n{quick_look_btn}\n{android_btn}\n\
         <button class=\"btn\" onclick=\"startWebXR()\">Start WebXR Immersive AR</button>\n{download_glb_btn}\n\
         <h4 style=\"margin:8px 0 0\">Live Dynamic Data</h4>\n<pre id=\"live-json\">{live_data_json}</pre>\n</aside>\n</main>\n\
         <script>\nfunction trackLaunch(ev){{fetch('/api/v1/analytics/events',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{experience_id:'{}',event_type:ev}})}}).catch(()=>{{}});}}\n\
         async function startWebXR(){{trackLaunch('ar_launch');if(!navigator.xr){{alert('WebXR not supported on this browser; use Quick Look, Scene Viewer, or interactive 3D preview.');return;}}try{{const ok=await navigator.xr.isSessionSupported('immersive-ar');if(!ok){{alert('immersive-ar session unsupported on this device');return;}}alert('WebXR immersive-ar device detected and ready');}}catch(e){{alert('WebXR check failed: '+e);}}}}\n\
         (function(){{const c=document.getElementById('ar-stage');if(!c)return;const ctx=c.getContext('2d');if(!ctx)return;let a=0;function draw(){{ctx.fillStyle='#090d16';ctx.fillRect(0,0,c.width,c.height);ctx.strokeStyle='#3b82f6';ctx.lineWidth=2;const cx=c.width/2,cy=c.height/2;const s=90;const pts=[[-1,-1,-1],[1,-1,-1],[1,1,-1],[-1,1,-1],[-1,-1,1],[1,-1,1],[1,1,1],[-1,1,1]].map(([x,y,z])=>{{const rx=x*Math.cos(a)-z*Math.sin(a);const rz=x*Math.sin(a)+z*Math.cos(a);const scale=3.2/(4.2+rz);return [cx+rx*s*scale,cy+y*s*scale];}});const edges=[[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];ctx.beginPath();for(const[i,j] of edges){{ctx.moveTo(pts[i][0],pts[i][1]);ctx.lineTo(pts[j][0],pts[j][1]);}}ctx.stroke();a+=0.015;requestAnimationFrame(draw);}}draw();}})();\n</script>\n</body>\n</html>",
        html_escape(&exp.experience_type),
        html_escape(&routing.explanation),
        routing.recommended_channel,
        html_escape(&exp.id),
    );
    Ok(Html(html))
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
