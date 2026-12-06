use crate::api;
use crate::pages::{AppCtx, StudioTab};
use crate::viewer::draw_preview_canvas;
use leptos::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[component]
pub fn ExperienceEditorView(ctx: AppCtx) -> impl IntoView {
    let canvas_ref = NodeRef::<leptos::html::Canvas>::new();
    let video_ref = NodeRef::<leptos::html::Video>::new();
    let dragging = RwSignal::new(false);
    let last_pt = RwSignal::new((0.0_f64, 0.0_f64));
    let cam_active = RwSignal::new(false);
    let auto_rotate = RwSignal::new(false);

    let exp_title = RwSignal::new("Product AR Showcase".to_string());
    let exp_type = RwSignal::new("model_3d".to_string());
    let live_json_text =
        RwSignal::new("{\"price\": \"$49\", \"status\": \"In Stock\"}".to_string());
    let webxr_msg = RwSignal::new(
        "Drag to orbit, scroll to zoom. Use Camera AR for live passthrough or WebXR / Quick Look on mobile."
            .to_string(),
    );

    Effect::new(move |_| {
        let scene = ctx.preview_scene.get();
        if let Some(canvas) = canvas_ref.get() {
            let html_canvas: &web_sys::HtmlCanvasElement = &canvas;
            draw_preview_canvas(html_canvas, &scene);
        }
    });

    let on_toggle_auto_rotate = move |_| {
        let next = !auto_rotate.get_untracked();
        auto_rotate.set(next);
        ctx.preview_scene.update(|s| s.auto_rotate = next);
        if next {
            spawn_local(async move {
                while auto_rotate.get_untracked() {
                    gloo::timers::future::TimeoutFuture::new(33).await;
                    if !auto_rotate.get_untracked() {
                        break;
                    }
                    ctx.preview_scene.update(|s| s.camera.orbit_delta(1.4, 0.0));
                }
            });
        }
    };

    let on_toggle_camera_ar = move |_| {
        let currently_on = cam_active.get_untracked();
        if currently_on {
            if let Some(vid) = video_ref.get_untracked() {
                let html_vid: &web_sys::HtmlVideoElement = &vid;
                if let Some(stream_obj) = html_vid.src_object()
                    && let Ok(ms) = stream_obj.dyn_into::<web_sys::MediaStream>()
                {
                    let tracks = ms.get_tracks();
                    for i in 0..tracks.length() {
                        let track = tracks.get(i);
                        if let Ok(stop_fn) = js_sys::Reflect::get(&track, &"stop".into())
                            && let Ok(func) = stop_fn.dyn_into::<js_sys::Function>()
                        {
                            let _ = func.call0(&track);
                        }
                    }
                }
                html_vid.set_src_object(None);
            }
            cam_active.set(false);
            ctx.preview_scene.update(|s| s.transparent_bg = false);
            webxr_msg.set("Camera passthrough AR stopped.".into());
            return;
        }

        spawn_local(async move {
            let Some(win) = web_sys::window() else {
                return;
            };
            let Ok(devices) = win.navigator().media_devices() else {
                webxr_msg.set("Camera API unavailable (requires localhost or HTTPS).".into());
                return;
            };
            let constraints = web_sys::MediaStreamConstraints::new();
            constraints.set_video(&wasm_bindgen::JsValue::TRUE);
            let Ok(promise) = devices.get_user_media_with_constraints(&constraints) else {
                webxr_msg.set("Could not request camera access.".into());
                return;
            };
            match JsFuture::from(promise).await {
                Ok(stream_val) => {
                    if let Ok(ms) = stream_val.dyn_into::<web_sys::MediaStream>()
                        && let Some(vid) = video_ref.get_untracked()
                    {
                        let html_vid: &web_sys::HtmlVideoElement = &vid;
                        html_vid.set_src_object(Some(&ms));
                        let _ = html_vid.play();
                        cam_active.set(true);
                        ctx.preview_scene.update(|s| s.transparent_bg = true);
                        webxr_msg.set(
                            "Live Camera Passthrough AR active — drag to position 3D model!".into(),
                        );
                    }
                }
                Err(e) => {
                    webxr_msg.set(format!("Camera permission denied or unavailable: {e:?}"));
                }
            }
        });
    };

    let on_create_exp = move |_| {
        let pid = ctx.selected_project_id.get_untracked();
        let t = exp_title.get_untracked();
        let et = exp_type.get_untracked();
        let aid = ctx.last_asset_id.get_untracked();
        let uid = ctx.last_usdz_id.get_untracked();
        spawn_local(async move {
            let p_opt = if aid.is_empty() {
                None
            } else {
                Some(aid.as_str())
            };
            let u_opt = if uid.is_empty() {
                None
            } else {
                Some(uid.as_str())
            };
            match api::create_experience(&pid, &t, &et, p_opt, u_opt).await {
                Ok(exp) => {
                    ctx.selected_exp_id.set(exp.id.clone());
                    ctx.banner
                        .set(format!("Created experience {} ({})", exp.title, exp.id));
                    ctx.refresh_workspace();
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    let on_publish = move |_| {
        let eid = ctx.selected_exp_id.get_untracked();
        if eid.is_empty() {
            ctx.banner
                .set("Select or create an AR experience first".into());
            return;
        }
        spawn_local(async move {
            match api::publish_experience(&eid).await {
                Ok(exp) => {
                    ctx.banner.set(format!(
                        "Published /ar/{} (slug /s/{})",
                        exp.id, exp.short_slug
                    ));
                    ctx.refresh_workspace();
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    let on_save_live = move |_| {
        let eid = ctx.selected_exp_id.get_untracked();
        let raw = live_json_text.get_untracked();
        spawn_local(async move {
            match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(v) => match api::update_experience_live_data(&eid, v).await {
                    Ok(_) => ctx.banner.set("Updated live AR JSON data!".into()),
                    Err(e) => ctx.banner.set(e),
                },
                Err(e) => ctx.banner.set(format!("Invalid JSON: {e}")),
            }
        });
    };

    let on_webxr = move |_| {
        spawn_local(async move {
            #[cfg(target_arch = "wasm32")]
            {
                if ar_webxr::wasm_xr::is_immersive_ar_supported().await {
                    match ar_webxr::wasm_xr::request_immersive_ar_session().await {
                        Ok(_) => webxr_msg.set("WebXR immersive-ar session acquired!".into()),
                        Err(e) => webxr_msg.set(format!("WebXR request failed: {e:?}")),
                    }
                } else {
                    webxr_msg.set("WebXR immersive-ar not available on this desktop browser; open /ar/{id} on iOS/Android/Quest.".into());
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                webxr_msg.set("WebXR available in browser WASM target.".into());
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;gap:8px;flex-wrap:wrap">
                    <h3 style="margin:0">"Interactive Rust WASM 3D & Camera AR"</h3>
                    <div style="display:flex;gap:6px;flex-wrap:wrap">
                        <button class=move || if auto_rotate.get() { "btn btn-primary" } else { "btn" } on:click=on_toggle_auto_rotate>"Spin"</button>
                        <button class="btn" on:click=move |_| ctx.preview_scene.update(|s| s.show_grid = !s.show_grid)>"Grid"</button>
                        <button class="btn" on:click=move |_| ctx.preview_scene.update(|s| s.wireframe = !s.wireframe)>"Wireframe"</button>
                        <button class="btn" on:click=move |_| ctx.preview_scene.update(|s| s.camera = ar_renderer::OrbitCamera::default())>"Reset Cam"</button>
                    </div>
                </div>
                <div class="viewport-stage">
                    <video
                        node_ref=video_ref
                        class="viewport-video"
                        autoplay=true
                        muted=true
                        playsinline=true
                        style=move || if cam_active.get() { "display:block" } else { "display:none" }
                    />
                    <canvas
                        node_ref=canvas_ref
                        class="viewport-canvas"
                        width="640"
                        height="400"
                        on:mousedown=move |ev: web_sys::MouseEvent| {
                            dragging.set(true);
                            last_pt.set((ev.client_x() as f64, ev.client_y() as f64));
                        }
                        on:mouseup=move |_| dragging.set(false)
                        on:mouseleave=move |_| dragging.set(false)
                        on:mousemove=move |ev: web_sys::MouseEvent| {
                            if dragging.get_untracked() {
                                let (lx, ly) = last_pt.get_untracked();
                                let nx = ev.client_x() as f64;
                                let ny = ev.client_y() as f64;
                                last_pt.set((nx, ny));
                                ctx.preview_scene.update(|s| s.camera.orbit_delta((nx - lx) as f32, (ny - ly) as f32));
                            }
                        }
                        on:touchstart=move |ev: web_sys::TouchEvent| {
                            if let Some(t) = ev.touches().item(0) {
                                dragging.set(true);
                                last_pt.set((t.client_x() as f64, t.client_y() as f64));
                            }
                        }
                        on:touchend=move |_| dragging.set(false)
                        on:touchmove=move |ev: web_sys::TouchEvent| {
                            if dragging.get_untracked()
                                && let Some(t) = ev.touches().item(0)
                            {
                                ev.prevent_default();
                                let (lx, ly) = last_pt.get_untracked();
                                let nx = t.client_x() as f64;
                                let ny = t.client_y() as f64;
                                last_pt.set((nx, ny));
                                ctx.preview_scene.update(|s| s.camera.orbit_delta((nx - lx) as f32, (ny - ly) as f32));
                            }
                        }
                        on:wheel=move |ev: web_sys::WheelEvent| {
                            ev.prevent_default();
                            let factor = if ev.delta_y() > 0.0 { 1.1 } else { 0.9 };
                            ctx.preview_scene.update(|s| s.camera.zoom_factor(factor));
                        }
                    />
                </div>
                <p style="font-size:12px;color:var(--muted)">{move || webxr_msg.get()}</p>
                <div style="display:flex;gap:8px;flex-wrap:wrap">
                    <button class=move || if cam_active.get() { "btn btn-danger" } else { "btn btn-primary" } on:click=on_toggle_camera_ar>
                        {move || if cam_active.get() { "Stop Camera AR" } else { "Start Camera Passthrough AR" }}
                    </button>
                    <button class="btn" on:click=on_webxr>"Test WebXR Immersive AR"</button>
                    {move || {
                        let eid = ctx.selected_exp_id.get();
                        (!eid.is_empty()).then(|| view! {
                            <a class="btn" href=format!("/ar/{eid}") target="_blank">"Open Public /ar/{id}"</a>
                        })
                    }}
                </div>
            </div>

            <div class="card">
                <h3>"Experience Binding, Live Data & Publishing"</h3>
                <div class="field">
                    <label>"Select Existing Experience"</label>
                    <select on:change=move |e| {
                        let eid = event_target_value(&e);
                        ctx.selected_exp_id.set(eid.clone());
                        if let Some(ex) = ctx.experiences.get_untracked().into_iter().find(|x| x.id == eid) {
                            if let Ok(pretty) = serde_json::to_string_pretty(&ex.live_data_json) {
                                live_json_text.set(pretty);
                            }
                            if let Some(uid) = ex.usdz_asset_id {
                                ctx.last_usdz_id.set(uid);
                            }
                            if let Some(aid) = ex.primary_asset_id {
                                ctx.last_asset_id.set(aid.clone());
                                ctx.load_asset_into_preview(aid, ex.title);
                            }
                        }
                    }>
                        <For
                            each=move || ctx.experiences.get()
                            key=|ex| ex.id.clone()
                            children=move |ex| {
                                let id = ex.id.clone();
                                let sel = id.clone();
                                view! {
                                    <option value=id selected=move || ctx.selected_exp_id.get() == sel>
                                        {format!("{} ({})", ex.title, ex.status)}
                                    </option>
                                }
                            }
                        />
                    </select>
                </div>
                <div class="field">
                    <label>"New Experience Title"</label>
                    <input type="text" prop:value=move || exp_title.get() on:input=move |e| exp_title.set(event_target_value(&e)) />
                </div>
                <div class="field">
                    <label>"Experience Type"</label>
                    <select on:change=move |e| exp_type.set(event_target_value(&e))>
                        <option value="model_3d">"3D Model"</option>
                        <option value="splat">"Gaussian Splat"</option>
                        <option value="text">"AR Text"</option>
                        <option value="logo">"AR Logo"</option>
                        <option value="photo">"AR Photo"</option>
                        <option value="portal">"AR Portal"</option>
                        <option value="face_filter">"AR Face Filter"</option>
                        <option value="interactive">"Interactive AR"</option>
                    </select>
                </div>
                <div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:14px">
                    <button class="btn btn-primary" on:click=on_create_exp>"Create Experience"</button>
                    <button class="btn btn-primary" on:click=on_publish>"Publish & Version"</button>
                    <button class="btn" on:click=move |_| ctx.active_tab.set(StudioTab::QrDesigner)>"Generate QR ->"</button>
                </div>
                <div class="field">
                    <label>"Live Dynamic Data (REST Data API JSON)"</label>
                    <textarea rows="4" prop:value=move || live_json_text.get() on:input=move |e| live_json_text.set(event_target_value(&e))></textarea>
                </div>
                <button class="btn" on:click=on_save_live>"Update Live Data"</button>
            </div>
        </div>
    }
}

#[component]
pub fn QrDesignerView(ctx: AppCtx) -> impl IntoView {
    let ec = RwSignal::new("H".to_string());
    let fg = RwSignal::new("#0F172A".to_string());
    let bg = RwSignal::new("#FFFFFF".to_string());
    let qr_png_url = RwSignal::new(String::new());
    let qr_svg_url = RwSignal::new(String::new());
    let qr_info = RwSignal::new(String::new());

    let on_gen_qr = move |_| {
        let eid = ctx.selected_exp_id.get_untracked();
        if eid.is_empty() {
            ctx.banner
                .set("Select or create an AR experience first!".into());
            return;
        }
        let ec_v = ec.get_untracked();
        let fg_v = fg.get_untracked();
        let bg_v = bg.get_untracked();
        spawn_local(async move {
            match api::create_qr_code(&eid, &ec_v, &fg_v, &bg_v).await {
                Ok(det) => {
                    qr_png_url.set(format!("/api/v1/qrcodes/{}/png", det.qr_code.id));
                    qr_svg_url.set(format!("/api/v1/qrcodes/{}/svg", det.qr_code.id));
                    qr_info.set(format!(
                        "Verified QR Target URL: {}\nDecoded URL Check: {:?}\nModules: {:?}",
                        det.qr_code.target_url, det.verified_decode_url, det.module_count
                    ));
                }
                Err(e) => qr_info.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"Dynamic AR QR Code Designer"</h3>
                <div class="field">
                    <label>"Error Correction Level"</label>
                    <select on:change=move |e| ec.set(event_target_value(&e))>
                        <option value="H" selected=true>"High (H — recommended)"</option>
                        <option value="Q">"Quartile (Q)"</option>
                        <option value="M">"Medium (M)"</option>
                        <option value="L">"Low (L)"</option>
                    </select>
                </div>
                <div style="display:flex;gap:14px;margin-bottom:14px">
                    <div class="field"><label>"Foreground"</label><input type="color" prop:value=move || fg.get() on:input=move |e| fg.set(event_target_value(&e)) /></div>
                    <div class="field"><label>"Background"</label><input type="color" prop:value=move || bg.get() on:input=move |e| bg.set(event_target_value(&e)) /></div>
                </div>
                <button class="btn btn-primary" on:click=on_gen_qr>"Generate & Decode-Verify QR Code"</button>
                <pre style="margin-top:12px">{move || qr_info.get()}</pre>
            </div>
            <div class="card" style="text-align:center">
                <h3>"QR Code Output"</h3>
                {move || {
                    let u = qr_png_url.get();
                    if u.is_empty() {
                        view! { <p style="color:var(--muted)">"No QR generated yet."</p> }.into_any()
                    } else {
                        view! {
                            <div>
                                <img src=u alt="AR QR Code" style="max-width:260px;border-radius:10px;background:#fff;padding:8px" />
                                <div style="margin-top:10px;display:flex;gap:10px;justify-content:center;flex-wrap:wrap">
                                    <a class="btn" href=move || qr_png_url.get() target="_blank">"Open PNG"</a>
                                    <a class="btn" href=move || qr_png_url.get() download="ar-qr.png">"Download PNG"</a>
                                    <a class="btn" href=move || qr_svg_url.get() target="_blank">"Open SVG"</a>
                                    <a class="btn" href=move || qr_svg_url.get() download="ar-qr.svg">"Download SVG"</a>
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}
