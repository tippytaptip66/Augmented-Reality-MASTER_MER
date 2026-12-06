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
        serde_json::to_string_pretty(&exp.live_data_json).unwrap_or_else(|_| "{}".to_string());
    let retarget = render_retargeting_tags(&exp.retargeting_config_json);
    let asset_label = if glb_url.is_some() {
        "Signed Primary Asset Ready"
    } else {
        "No primary 3D asset bound yet"
    };
    let glb_js_url = glb_url.as_deref().map(html_escape).unwrap_or_default();

    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{title_esc} — AR Runtime</title>\n{retarget}\n\
         <style>body{{margin:0;background:#090d16;color:#f8fafc;font-family:system-ui,-apple-system,sans-serif;display:flex;flex-direction:column;min-height:100vh}}\
         header{{padding:16px 24px;border-bottom:1px solid #1e293b;display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}}\
         main{{flex:1;display:grid;grid-template-columns:1fr 340px;gap:16px;padding:16px}}@media(max-width:860px){{main{{grid-template-columns:1fr}}}}\
         .stage{{background:radial-gradient(circle at 50% 35%,#1e293b,#090d16);border:1px solid #334155;border-radius:16px;position:relative;min-height:460px;display:flex;flex-direction:column;justify-content:center;align-items:center;overflow:hidden}}\
         .stage-wrap{{position:relative;width:100%;height:440px;display:flex;align-items:center;justify-content:center}}\
         #cam-feed{{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;display:none}}\
         #ar-stage{{position:relative;width:100%;height:100%;cursor:grab;touch-action:none}}\
         .toolbar{{position:absolute;top:12px;right:12px;display:flex;gap:6px;z-index:2;flex-wrap:wrap}}\
         .panel{{background:#0f172a;border:1px solid #1e293b;border-radius:16px;padding:18px;display:flex;flex-direction:column;gap:12px}}\
         .btn{{display:inline-block;text-align:center;text-decoration:none;padding:10px 14px;border-radius:10px;font-weight:600;font-size:13px;cursor:pointer;border:1px solid #334155;color:#f8fafc;background:#1e293b}}\
         .btn-sm{{padding:6px 10px;font-size:12px}}\
         .btn-primary{{background:#2563eb;border-color:#3b82f6}}.btn-accent{{background:#059669;border-color:#10b981}}.btn-danger{{background:#dc2626;border-color:#ef4444}}\
         .pill{{display:inline-block;padding:4px 10px;border-radius:999px;background:#1e293b;font-size:12px;color:#93c5fd}}\
         pre{{background:#020617;padding:10px;border-radius:8px;overflow:auto;font-size:12px;border:1px solid #1e293b}}</style>\n</head>\n\
         <body>\n<header><div><strong>{title_esc}</strong> <span class=\"pill\">{}</span></div><div class=\"pill\" id=\"stage-status\">{asset_label}</div></header>\n\
         <main>\n<div class=\"stage\">\n<div class=\"toolbar\"><button class=\"btn btn-sm\" onclick=\"toggleSpin()\">Spin</button><button class=\"btn btn-sm\" onclick=\"toggleWire()\">Wireframe</button><button class=\"btn btn-sm\" onclick=\"resetCam()\">Reset</button></div>\n\
         <div class=\"stage-wrap\"><video id=\"cam-feed\" autoplay playsinline muted></video><canvas id=\"ar-stage\" width=\"760\" height=\"440\"></canvas></div>\n\
         <p id=\"ar-note\" style=\"font-size:13px;color:#94a3b8;margin:8px 16px\">{} (Channel: {:?})</p></div>\n\
         <aside class=\"panel\">\n<h3 style=\"margin:0\">AR Launch Modes</h3>\n{quick_look_btn}\n{android_btn}\n\
         <button id=\"cam-btn\" class=\"btn btn-primary\" onclick=\"toggleCameraAR()\">Start Camera Passthrough AR</button>\n\
         <button class=\"btn\" onclick=\"startWebXR()\">Start WebXR Immersive AR</button>\n{download_glb_btn}\n\
         <h4 style=\"margin:8px 0 0\">Live Dynamic Data</h4>\n<pre id=\"live-json\">{live_data_json}</pre>\n</aside>\n</main>\n\
         <script>\nconst GLB_URL=\"{glb_js_url}\";\nfunction trackLaunch(ev){{fetch('/api/v1/analytics/events',{{method:'POST',headers:{{'Content-Type':'application/json'}},body:JSON.stringify({{experience_id:'{}',event_type:ev}})}}).catch(()=>{{}});}}\n\
         let camStream=null;async function toggleCameraAR(){{const v=document.getElementById('cam-feed'),b=document.getElementById('cam-btn'),n=document.getElementById('ar-note');if(camStream){{camStream.getTracks().forEach(t=>t.stop());camStream=null;v.srcObject=null;v.style.display='none';b.textContent='Start Camera Passthrough AR';b.className='btn btn-primary';return;}}if(!navigator.mediaDevices||!navigator.mediaDevices.getUserMedia){{n.textContent='Camera API unavailable (requires HTTPS or localhost).';return;}}try{{camStream=await navigator.mediaDevices.getUserMedia({{video:{{facingMode:'environment'}}}});v.srcObject=camStream;v.style.display='block';b.textContent='Stop Camera AR';b.className='btn btn-danger';trackLaunch('ar_launch');n.textContent='Camera Passthrough AR active — drag to orbit & place model.';}}catch(e){{n.textContent='Camera access denied: '+e;}}}}\n\
         async function startWebXR(){{const n=document.getElementById('ar-note');trackLaunch('ar_launch');if(!navigator.xr){{n.textContent='WebXR unavailable on this browser; use Camera Passthrough AR, Quick Look, or Scene Viewer.';return;}}try{{const ok=await navigator.xr.isSessionSupported('immersive-ar');if(!ok){{n.textContent='WebXR immersive-ar unsupported on this device; use Camera Passthrough AR.';return;}}const sess=await navigator.xr.requestSession('immersive-ar',{{optionalFeatures:['hit-test','local-floor']}});n.textContent='WebXR immersive-ar session started!';sess.addEventListener('end',()=>{{n.textContent='WebXR session ended.';}});}}catch(e){{n.textContent='WebXR launch error: '+e;}}}}\n\
         let yaw=0.5,pitch=0.35,dist=2.8,spin=true,wire=false,mesh=null;\nfunction toggleSpin(){{spin=!spin;}}function toggleWire(){{wire=!wire;}}function resetCam(){{yaw=0.5;pitch=0.35;dist=2.8;}}\n\
         function parseGlb(buf){{const dv=new DataView(buf);if(dv.byteLength<20||dv.getUint32(0,true)!==0x46546C67)return null;let off=12,json=null,bin=null;while(off+8<=dv.byteLength){{const len=dv.getUint32(off,true),typ=dv.getUint32(off+4,true);const slice=buf.slice(off+8,off+8+len);if(typ===0x4E4F534A)json=JSON.parse(new TextDecoder().decode(slice));else if(typ===0x004E4942)bin=slice;off+=8+len;}}if(!json||!bin||!json.meshes||!json.meshes.length)return null;const prim=json.meshes[0].primitives[0];if(!prim||prim.attributes.POSITION===undefined)return null;\n\
         function readAcc(idx){{const acc=json.accessors[idx],bv=json.bufferViews[acc.bufferView];const bo=(bv.byteOffset||0)+(acc.byteOffset||0);const cnt=acc.count;const comp=acc.componentType;\n\
         if(comp===5126){{const k=acc.type==='VEC3'?3:acc.type==='VEC4'?4:acc.type==='VEC2'?2:1;const out=new Float32Array(cnt*k);const s=bv.byteStride||(k*4);for(let i=0;i<cnt;i++)for(let j=0;j<k;j++)out[i*k+j]=new DataView(bin).getFloat32(bo+i*s+j*4,true);return out;}}\n\
         if(comp===5125){{const out=new Uint32Array(cnt);const d=new DataView(bin);for(let i=0;i<cnt;i++)out[i]=d.getUint32(bo+i*4,true);return out;}}\n\
         if(comp===5123){{const out=new Uint32Array(cnt);const d=new DataView(bin);for(let i=0;i<cnt;i++)out[i]=d.getUint16(bo+i*2,true);return out;}}return null;}}\n\
         const pos=readAcc(prim.attributes.POSITION);if(!pos)return null;const idx=prim.indices!==undefined?readAcc(prim.indices):null;const col=prim.attributes.COLOR_0!==undefined?readAcc(prim.attributes.COLOR_0):null;\n\
         let minX=1e9,minY=1e9,minZ=1e9,maxX=-1e9,maxY=-1e9,maxZ=-1e9;for(let i=0;i<pos.length;i+=3){{minX=Math.min(minX,pos[i]);minY=Math.min(minY,pos[i+1]);minZ=Math.min(minZ,pos[i+2]);maxX=Math.max(maxX,pos[i]);maxY=Math.max(maxY,pos[i+1]);maxZ=Math.max(maxZ,pos[i+2]);}}\n\
         const cx=(minX+maxX)/2,cy=(minY+maxY)/2,cz=(minZ+maxZ)/2,sc=1.4/Math.max(maxX-minX,maxY-minY,maxZ-minZ,1e-5);for(let i=0;i<pos.length;i+=3){{pos[i]=(pos[i]-cx)*sc;pos[i+1]=(pos[i+1]-cy)*sc;pos[i+2]=(pos[i+2]-cz)*sc;}}\n\
         const mat=(json.materials&&json.materials[0]&&json.materials[0].pbrMetallicRoughness&&json.materials[0].pbrMetallicRoughness.baseColorFactor)||[0.35,0.65,0.98,1];return {{pos,idx,col,mat}};}}\n\
         (function(){{const c=document.getElementById('ar-stage');if(!c)return;const ctx=c.getContext('2d');if(!ctx)return;\n\
         let drag=false,lx=0,ly=0;c.addEventListener('mousedown',e=>{{drag=true;lx=e.clientX;ly=e.clientY;spin=false;}});window.addEventListener('mouseup',()=>drag=false);window.addEventListener('mousemove',e=>{{if(!drag)return;yaw+=(e.clientX-lx)*0.01;pitch=Math.max(-1.3,Math.min(1.3,pitch+(e.clientY-ly)*0.01));lx=e.clientX;ly=e.clientY;}});\n\
         c.addEventListener('touchstart',e=>{{if(e.touches[0]){{drag=true;lx=e.touches[0].clientX;ly=e.touches[0].clientY;spin=false;}}}});c.addEventListener('touchend',()=>drag=false);c.addEventListener('touchmove',e=>{{if(!drag||!e.touches[0])return;e.preventDefault();yaw+=(e.touches[0].clientX-lx)*0.01;pitch=Math.max(-1.3,Math.min(1.3,pitch+(e.touches[0].clientY-ly)*0.01));lx=e.touches[0].clientX;ly=e.touches[0].clientY;}},{{passive:false}});\n\
         c.addEventListener('wheel',e=>{{e.preventDefault();dist=Math.max(1.1,Math.min(8.0,dist*(e.deltaY>0?1.1:0.9)));}},{{passive:false}});\n\
         if(GLB_URL){{fetch(GLB_URL).then(r=>r.arrayBuffer()).then(b=>{{mesh=parseGlb(b);const st=document.getElementById('stage-status');if(mesh&&st)st.textContent='3D GLB Loaded ('+(mesh.pos.length/3)+' verts)';}}).catch(()=>{{}});}}\n\
         function draw(){{const W=c.width=c.clientWidth||760,H=c.height=c.clientHeight||440;if(camStream)ctx.clearRect(0,0,W,H);else{{ctx.fillStyle='#090d16';ctx.fillRect(0,0,W,H);}}\n\
         if(spin)yaw+=0.008;const cy=Math.cos(yaw),sy=Math.sin(yaw),cp=Math.cos(pitch),sp=Math.sin(pitch),fov=Math.min(W,H)*0.78;\n\
         function proj(x,y,z){{const x1=x*cy-z*sy,z1=x*sy+z*cy,y2=y*cp-z1*sp,z2=y*sp+z1*cp+dist;if(z2<=0.2)return null;return [W/2+x1*fov/z2,H/2-y2*fov/z2,z2,x1,y2,z2];}}\n\
         if(mesh){{const tris=[];const triN=mesh.idx?mesh.idx.length/3:mesh.pos.length/9;const step=Math.max(1,Math.floor(triN/3500));\n\
         for(let t=0;t<triN;t+=step){{const i0=mesh.idx?mesh.idx[t*3]:t*3,i1=mesh.idx?mesh.idx[t*3+1]:t*3+1,i2=mesh.idx?mesh.idx[t*3+2]:t*3+2;\n\
         const p0=proj(mesh.pos[i0*3],mesh.pos[i0*3+1],mesh.pos[i0*3+2]),p1=proj(mesh.pos[i1*3],mesh.pos[i1*3+1],mesh.pos[i1*3+2]),p2=proj(mesh.pos[i2*3],mesh.pos[i2*3+1],mesh.pos[i2*3+2]);if(!p0||!p1||!p2)continue;\n\
         const ux=p1[3]-p0[3],uy=p1[4]-p0[4],uz=p1[5]-p0[5],vx=p2[3]-p0[3],vy=p2[4]-p0[4],vz=p2[5]-p0[5];const nx=uy*vz-uz*vy,ny=uz*vx-ux*vz,nz=ux*vy-uy*vx;const nl=Math.hypot(nx,ny,nz);if(nl<1e-6)continue;if(!wire&&nz>0)continue;\n\
         const shade=Math.min(1,0.28+0.72*Math.max(0,(nx*0.4+ny*0.8-nz*0.45)/nl));const c0=mesh.col?[mesh.col[i0*4],mesh.col[i0*4+1],mesh.col[i0*4+2]]:[1,1,1];\n\
         const r=Math.round(Math.min(1,mesh.mat[0]*c0[0]*shade)*255),g=Math.round(Math.min(1,mesh.mat[1]*c0[1]*shade)*255),b=Math.round(Math.min(1,mesh.mat[2]*c0[2]*shade)*255);\n\
         tris.push([p0[0],p0[1],p1[0],p1[1],p2[0],p2[1],(p0[2]+p1[2]+p2[2])/3,'rgb('+r+','+g+','+b+')']);}}\n\
         tris.sort((a,b)=>b[6]-a[6]);for(const t of tris){{ctx.beginPath();ctx.moveTo(t[0],t[1]);ctx.lineTo(t[2],t[3]);ctx.lineTo(t[4],t[5]);ctx.closePath();if(wire){{ctx.strokeStyle=t[7];ctx.stroke();}}else{{ctx.fillStyle=t[7];ctx.fill();}}}}\n\
         }}else{{ctx.strokeStyle='#3b82f6';ctx.lineWidth=2;const pts=[[-0.6,-0.6,-0.6],[0.6,-0.6,-0.6],[0.6,0.6,-0.6],[-0.6,0.6,-0.6],[-0.6,-0.6,0.6],[0.6,-0.6,0.6],[0.6,0.6,0.6],[-0.6,0.6,0.6]].map(p=>proj(p[0],p[1],p[2]));\n\
         const edges=[[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];ctx.beginPath();for(const[i,j] of edges){{if(pts[i]&&pts[j]){{ctx.moveTo(pts[i][0],pts[i][1]);ctx.lineTo(pts[j][0],pts[j][1]);}}}}ctx.stroke();}}\n\
         requestAnimationFrame(draw);}}draw();}})();\n</script>\n</body>\n</html>",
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
