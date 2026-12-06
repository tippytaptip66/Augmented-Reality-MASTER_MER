use crate::api;
use crate::pages::AppCtx;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;

fn extract_files(ev: &web_sys::Event) -> Vec<web_sys::File> {
    let mut out = Vec::new();
    if let Some(input) = ev
        .target()
        .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
        && let Some(files) = input.files()
    {
        for i in 0..files.length() {
            if let Some(f) = files.item(i) {
                out.push(f);
            }
        }
    }
    out
}

fn spawn_job_poller(ctx: AppCtx, job_id: String, log_sig: RwSignal<String>) {
    ctx.last_job_id.set(job_id.clone());
    spawn_local(async move {
        for _ in 0..90 {
            gloo::timers::future::TimeoutFuture::new(700).await;
            match api::fetch_job(&job_id).await {
                Ok(status) => {
                    let msg_lines: Vec<String> = status
                        .events
                        .iter()
                        .map(|e| format!("[{}%] {}: {}", e.progress_pct, e.event_type, e.message))
                        .collect();
                    log_sig.set(format!(
                        "Job {} [{}] ({}%)\n{}",
                        status.job.id,
                        status.job.status,
                        status.job.progress_pct,
                        msg_lines.join("\n")
                    ));
                    if status.job.status == "succeeded" {
                        if let Some(out) = &status.job.output_payload_json {
                            let glb_opt = out
                                .get("glb_asset_id")
                                .and_then(|v| v.as_str())
                                .or_else(|| {
                                    out.get("outputs")
                                        .and_then(|o| o.get("glb_asset_id"))
                                        .and_then(|v| v.as_str())
                                })
                                .or_else(|| out.get("spz_asset_id").and_then(|v| v.as_str()))
                                .or_else(|| out.get("asset_id").and_then(|v| v.as_str()));
                            let usdz_opt = out
                                .get("usdz_asset_id")
                                .and_then(|v| v.as_str())
                                .or_else(|| {
                                    out.get("outputs")
                                        .and_then(|o| o.get("usdz_asset_id"))
                                        .and_then(|v| v.as_str())
                                });
                            if let Some(gid) = glb_opt {
                                ctx.last_asset_id.set(gid.to_string());
                                ctx.load_asset_into_preview(
                                    gid.to_string(),
                                    status.job.job_type.clone(),
                                );
                            }
                            if let Some(uid) = usdz_opt {
                                ctx.last_usdz_id.set(uid.to_string());
                            }
                        }
                        break;
                    } else if status.job.status == "failed" || status.job.status == "canceled" {
                        break;
                    }
                }
                Err(e) => {
                    log_sig.set(format!("Job poll error: {e}"));
                    break;
                }
            }
        }
    });
}

#[component]
pub fn UploadConvertStudio(ctx: AppCtx) -> impl IntoView {
    let target_tris = RwSignal::new("4000".to_string());
    let target_fmt = RwSignal::new("usdz".to_string());
    let job_log = RwSignal::new("Upload a 3D model, image, or video to begin.".to_string());

    let on_upload = move |ev: web_sys::Event| {
        let files = extract_files(&ev);
        let pid = ctx.selected_project_id.get_untracked();
        if let Some(file) = files.into_iter().next() {
            spawn_local(async move {
                let p_opt = if pid.is_empty() {
                    None
                } else {
                    Some(pid.as_str())
                };
                match api::upload_file(p_opt, &file).await {
                    Ok(det) => {
                        ctx.last_asset_id.set(det.asset.id.clone());
                        ctx.last_source_asset_id.set(det.asset.id.clone());
                        ctx.banner.set(format!(
                            "Uploaded {} ({})",
                            det.asset.filename, det.asset.id
                        ));
                        job_log.set(format!(
                            "Uploaded asset {}\nKind: {}\nSigned URL ready",
                            det.asset.id, det.asset.asset_kind
                        ));
                        ctx.load_asset_into_preview(det.asset.id, det.asset.filename);
                    }
                    Err(e) => ctx.banner.set(format!("Upload failed: {e}")),
                }
            });
        }
    };

    let on_optimize = move |_| {
        let aid = ctx.last_asset_id.get_untracked();
        let pid = ctx.selected_project_id.get_untracked();
        let tris = target_tris.get_untracked().parse::<u64>().unwrap_or(4000);
        spawn_local(async move {
            let payload = serde_json::json!({
                "project_id": if pid.is_empty() { serde_json::Value::Null } else { pid.into() },
                "asset_id": aid,
                "target_triangles": tris,
                "ratio": 0.5
            });
            match api::enqueue_generation(
                &format!(
                    "/api/v1/models/{}/optimize",
                    ctx.last_asset_id.get_untracked()
                ),
                payload,
            )
            .await
            {
                Ok(job) => spawn_job_poller(ctx, job.id, job_log),
                Err(e) => job_log.set(e),
            }
        });
    };

    let on_convert = move |_| {
        let aid = ctx.last_asset_id.get_untracked();
        let pid = ctx.selected_project_id.get_untracked();
        let fmt = target_fmt.get_untracked();
        spawn_local(async move {
            let payload = serde_json::json!({
                "project_id": if pid.is_empty() { serde_json::Value::Null } else { pid.into() },
                "asset_id": aid,
                "target_format": fmt
            });
            match api::enqueue_generation(
                &format!(
                    "/api/v1/models/{}/convert",
                    ctx.last_asset_id.get_untracked()
                ),
                payload,
            )
            .await
            {
                Ok(job) => spawn_job_poller(ctx, job.id, job_log),
                Err(e) => job_log.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"3D Asset Upload, Optimization & Conversion"</h3>
                <div class="dropzone">
                    <p>"Select .glb, .gltf, .obj, .stl, .ply, .usdz, .spz, .png, .svg, or .mp4"</p>
                    <input type="file" on:change=on_upload />
                </div>
                <div class="field">
                    <label>"Target Asset ID"</label>
                    <input type="text" prop:value=move || ctx.last_asset_id.get() on:input=move |e| ctx.last_asset_id.set(event_target_value(&e)) />
                </div>
                <div class="field">
                    <label>"QEM Simplification Target Triangles"</label>
                    <input type="number" prop:value=move || target_tris.get() on:input=move |e| target_tris.set(event_target_value(&e)) />
                </div>
                <div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:14px">
                    <button class="btn btn-primary" on:click=on_optimize>"Optimize Mesh (QEM + Meshopt)"</button>
                </div>
                <div class="field">
                    <label>"Convert to Format"</label>
                    <select on:change=move |e| target_fmt.set(event_target_value(&e))>
                        <option value="usdz">"Apple USDZ (.usdz)"</option>
                        <option value="glb">"Binary glTF (.glb)"</option>
                        <option value="gltf">"Embedded glTF (.gltf)"</option>
                        <option value="obj">"Wavefront OBJ (.obj)"</option>
                        <option value="stl">"Binary STL (.stl)"</option>
                        <option value="ply">"ASCII PLY (.ply)"</option>
                    </select>
                </div>
                <button class="btn" on:click=on_convert>"Convert 3D Asset"</button>
            </div>
            <div class="card">
                <h3>"Job Progress & Output"</h3>
                <pre>{move || job_log.get()}</pre>
            </div>
        </div>
    }
}

#[component]
pub fn ImageAndCaptureStudio(ctx: AppCtx) -> impl IntoView {
    let uploaded_ids = RwSignal::new(Vec::<String>::new());
    let voxel_res = RwSignal::new("48".to_string());
    let prompt = RwSignal::new("inspect subject and silhouette".to_string());
    let job_log = RwSignal::new(
        "Upload single image (Image-to-3D / AI Analysis) or 2+ views / MP4 video.".to_string(),
    );

    let on_multi_upload = move |ev: web_sys::Event| {
        let files = extract_files(&ev);
        let pid = ctx.selected_project_id.get_untracked();
        spawn_local(async move {
            let mut ids = Vec::new();
            let mut errs = Vec::new();
            for f in files {
                let p_opt = if pid.is_empty() {
                    None
                } else {
                    Some(pid.as_str())
                };
                match api::upload_file(p_opt, &f).await {
                    Ok(det) => {
                        ctx.last_asset_id.set(det.asset.id.clone());
                        ctx.last_source_asset_id.set(det.asset.id.clone());
                        ctx.banner.set(format!(
                            "Uploaded {} ({})",
                            det.asset.filename, det.asset.id
                        ));
                        ids.push(det.asset.id);
                    }
                    Err(e) => errs.push(format!("{}: {e}", f.name())),
                }
            }
            if !ids.is_empty() {
                uploaded_ids.set(ids.clone());
                let mut msg = format!("Uploaded {} source asset(s): {:?}", ids.len(), ids);
                if !errs.is_empty() {
                    msg.push_str(&format!("\nUpload errors: {}", errs.join("; ")));
                }
                job_log.set(msg);
            } else if !errs.is_empty() {
                let err_msg = format!("Upload failed: {}", errs.join("; "));
                ctx.banner.set(err_msg.clone());
                job_log.set(err_msg);
            }
        });
    };

    let run_single = move |endpoint: &'static str| {
        let aid = uploaded_ids
            .get_untracked()
            .into_iter()
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ctx.last_source_asset_id.get_untracked());
        if aid.is_empty() {
            job_log.set("Upload an image or video first.".to_string());
            return;
        }
        let pid = ctx.selected_project_id.get_untracked();
        let vox = voxel_res.get_untracked().parse::<u64>().unwrap_or(48);
        let pr = prompt.get_untracked();
        spawn_local(async move {
            let payload = serde_json::json!({
                "project_id": if pid.is_empty() { serde_json::Value::Null } else { pid.into() },
                "asset_id": aid,
                "voxel_resolution": vox,
                "prompt": pr
            });
            match api::enqueue_generation(endpoint, payload).await {
                Ok(j) => spawn_job_poller(ctx, j.id, job_log),
                Err(e) => job_log.set(e),
            }
        });
    };

    let run_multi = move |endpoint: &'static str| {
        let mut ids = uploaded_ids.get_untracked();
        if ids.is_empty() {
            let src = ctx.last_source_asset_id.get_untracked();
            if !src.is_empty() {
                ids.push(src);
            }
        }
        if ids.is_empty() {
            job_log.set("Upload 2+ images (or a mesh/SPZ for 3DGS) first.".to_string());
            return;
        }
        let pid = ctx.selected_project_id.get_untracked();
        spawn_local(async move {
            let payload = serde_json::json!({
                "project_id": if pid.is_empty() { serde_json::Value::Null } else { pid.into() },
                "asset_ids": ids
            });
            match api::enqueue_generation(endpoint, payload).await {
                Ok(j) => spawn_job_poller(ctx, j.id, job_log),
                Err(e) => job_log.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"Image-to-3D, Photogrammetry, Video-to-3D & 3DGS"</h3>
                <div class="dropzone">
                    <p>"Upload 1 image, multiple overlapping photos, or an MP4/MOV video"</p>
                    <input type="file" multiple=true on:change=on_multi_upload />
                </div>
                <div class="field">
                    <label>"Active Source Asset ID"</label>
                    <input type="text" prop:value=move || {
                        uploaded_ids.get().into_iter().next().unwrap_or_else(|| ctx.last_source_asset_id.get())
                    } on:input=move |e| {
                        let v = event_target_value(&e);
                        ctx.last_source_asset_id.set(v.clone());
                        if v.is_empty() {
                            uploaded_ids.set(Vec::new());
                        } else {
                            uploaded_ids.set(vec![v]);
                        }
                    } />
                </div>
                <div class="field">
                    <label>"Image-to-3D Voxel Resolution"</label>
                    <input type="number" prop:value=move || voxel_res.get() on:input=move |e| voxel_res.set(event_target_value(&e)) />
                </div>
                <div class="field">
                    <label>"AI Image Analysis Prompt"</label>
                    <input type="text" prop:value=move || prompt.get() on:input=move |e| prompt.set(event_target_value(&e)) />
                </div>
                <div style="display:flex;gap:8px;flex-wrap:wrap">
                    <button class="btn btn-primary" on:click=move |_| run_single("/api/v1/generate/image-to-3d")>"Image-to-3D"</button>
                    <button class="btn btn-primary" on:click=move |_| run_multi("/api/v1/generate/photogrammetry")>"Multi-Image SfM + MVS"</button>
                    <button class="btn btn-primary" on:click=move |_| run_single("/api/v1/generate/video-to-3d")>"Video-to-3D"</button>
                    <button class="btn btn-primary" on:click=move |_| run_multi("/api/v1/generate/gaussian-splat")>"3D Gaussian Splat"</button>
                    <button class="btn" on:click=move |_| run_single("/api/v1/ai/analyze-image")>"AI Image Analysis"</button>
                </div>
            </div>
            <div class="card">
                <h3>"Pipeline Execution & Telemetry"</h3>
                <pre>{move || job_log.get()}</pre>
            </div>
        </div>
    }
}

#[component]
pub fn Generators3dStudio(ctx: AppCtx) -> impl IntoView {
    let text_val = RwSignal::new("HELLO AR".to_string());
    let color_hex = RwSignal::new("#2563EB".to_string());
    let depth_val = RwSignal::new("0.20".to_string());
    let relief_val = RwSignal::new("0.04".to_string());
    let job_log = RwSignal::new("Configure AR Text or upload SVG/Photo/360 Panorama.".to_string());

    let on_upload = move |ev: web_sys::Event| {
        let files = extract_files(&ev);
        let pid = ctx.selected_project_id.get_untracked();
        if let Some(f) = files.into_iter().next() {
            spawn_local(async move {
                let p_opt = if pid.is_empty() {
                    None
                } else {
                    Some(pid.as_str())
                };
                match api::upload_file(p_opt, &f).await {
                    Ok(d) => {
                        ctx.last_asset_id.set(d.asset.id.clone());
                        ctx.last_source_asset_id.set(d.asset.id.clone());
                        job_log.set(format!("Ready asset {} ({})", d.asset.id, d.asset.filename));
                    }
                    Err(e) => job_log.set(e),
                }
            });
        }
    };

    let on_preview_text_local = move |_| {
        let t = text_val.get_untracked();
        let d = depth_val.get_untracked().parse::<f32>().unwrap_or(0.2);
        if let Ok(mesh) = ar_mesh::generate_text_mesh(&t, None, d, 0.015, [0.24, 0.56, 0.98, 1.0]) {
            ctx.preview_scene.update(|s| {
                s.mesh = Some(mesh);
                s.status_label = format!("WASM Text: {t}");
            });
            ctx.banner
                .set("Rendered 3D text locally inside Rust WASM!".to_string());
        }
    };

    let trigger = move |endpoint: &'static str| {
        let pid = ctx.selected_project_id.get_untracked();
        let aid = ctx.last_source_asset_id.get_untracked();
        let requires_asset = matches!(
            endpoint,
            "/api/v1/generate/logo" | "/api/v1/generate/photo" | "/api/v1/generate/portal"
        );
        if requires_asset && aid.is_empty() {
            job_log.set("Upload an SVG or image asset first.".to_string());
            return;
        }
        let t = text_val.get_untracked();
        let col = color_hex.get_untracked();
        let d = depth_val.get_untracked().parse::<f32>().unwrap_or(0.2);
        let rel = relief_val.get_untracked().parse::<f32>().unwrap_or(0.04);
        spawn_local(async move {
            let payload = serde_json::json!({
                "project_id": if pid.is_empty() { serde_json::Value::Null } else { pid.into() },
                "asset_id": if aid.is_empty() { serde_json::Value::Null } else { aid.into() },
                "text": t,
                "color_hex": col,
                "depth": d,
                "relief_depth": rel
            });
            match api::enqueue_generation(endpoint, payload).await {
                Ok(j) => spawn_job_poller(ctx, j.id, job_log),
                Err(e) => job_log.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"AR Text, Logo, Photo, Portal & Face Filter"</h3>
                <div class="field">
                    <label>"AR Text String"</label>
                    <input type="text" prop:value=move || text_val.get() on:input=move |e| text_val.set(event_target_value(&e)) />
                </div>
                <div class="field">
                    <label>"Primary Color Hex & Depth"</label>
                    <div style="display:flex;gap:8px">
                        <input type="color" prop:value=move || color_hex.get() on:input=move |e| color_hex.set(event_target_value(&e)) />
                        <input type="text" prop:value=move || depth_val.get() on:input=move |e| depth_val.set(event_target_value(&e)) />
                    </div>
                </div>
                <div class="field">
                    <label>"Upload SVG / Image / 360 Equirectangular Asset (Optional for Text)"</label>
                    <input type="file" on:change=on_upload />
                </div>
                <div style="display:flex;gap:8px;flex-wrap:wrap">
                    <button class="btn" on:click=on_preview_text_local>"Preview Text in WASM"</button>
                    <button class="btn btn-primary" on:click=move |_| trigger("/api/v1/generate/text")>"Generate AR Text (GLB+USDZ)"</button>
                    <button class="btn btn-primary" on:click=move |_| trigger("/api/v1/generate/logo")>"Generate AR Logo"</button>
                    <button class="btn btn-primary" on:click=move |_| trigger("/api/v1/generate/photo")>"Generate AR Photo"</button>
                    <button class="btn btn-primary" on:click=move |_| trigger("/api/v1/generate/portal")>"Generate AR Portal 360"</button>
                    <button class="btn" on:click=move |_| trigger("/api/v1/generate/face-filter")>"Generate Face Filter"</button>
                </div>
            </div>
            <div class="card">
                <h3>"Generator Status"</h3>
                <pre>{move || job_log.get()}</pre>
            </div>
        </div>
    }
}
