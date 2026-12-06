use crate::api;
use crate::pages::{AppCtx, StudioTab};
use ar_core::AssetRecord;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn AuthView(ctx: AppCtx) -> impl IntoView {
    let is_register = RwSignal::new(false);
    let email = RwSignal::new(String::new());
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let error = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let on_submit = move |_| {
        busy.set(true);
        error.set(String::new());
        let reg_mode = is_register.get_untracked();
        let em = email.get_untracked();
        let un = username.get_untracked();
        let pw = password.get_untracked();
        spawn_local(async move {
            let res = if reg_mode {
                api::register_user(&em, &un, &pw).await
            } else {
                api::login_user(&em, &pw).await
            };
            busy.set(false);
            match res {
                Ok(auth) => {
                    ctx.user.set(Some(auth.user));
                    ctx.refresh_workspace();
                }
                Err(msg) => error.set(msg),
            }
        });
    };

    view! {
        <div style="max-width:440px;margin:70px auto;padding:16px">
            <div class="card">
                <h2 style="margin-bottom:4px">"AR Platform — Clean-Room Rust Studio"</h2>
                <p style="color:var(--muted);font-size:13px;margin-top:0">
                    "Independent self-hostable WebXR, photogrammetry, 3DGS & dynamic QR studio."
                </p>
                <div style="display:flex;gap:8px;margin-bottom:14px">
                    <button
                        class=move || if !is_register.get() { "btn btn-primary" } else { "btn" }
                        on:click=move |_| is_register.set(false)
                    >"Sign In"</button>
                    <button
                        class=move || if is_register.get() { "btn btn-primary" } else { "btn" }
                        on:click=move |_| is_register.set(true)
                    >"Register"</button>
                </div>

                <div class="field">
                    <label>{move || if is_register.get() { "Email" } else { "Email or Username" }}</label>
                    <input
                        type=move || if is_register.get() { "email" } else { "text" }
                        placeholder=move || if is_register.get() { "creator@example.com" } else { "admin or creator@example.com" }
                        prop:value=move || email.get()
                        on:input=move |ev| email.set(event_target_value(&ev))
                    />
                </div>

                {move || is_register.get().then(|| view! {
                    <div class="field">
                        <label>"Username"</label>
                        <input
                            type="text"
                            placeholder="creator"
                            prop:value=move || username.get()
                            on:input=move |ev| username.set(event_target_value(&ev))
                        />
                    </div>
                })}

                <div class="field">
                    <label>"Password (min 8 chars)"</label>
                    <input
                        type="password"
                        prop:value=move || password.get()
                        on:input=move |ev| password.set(event_target_value(&ev))
                    />
                </div>

                {move || (!error.get().is_empty()).then(|| view! {
                    <p style="color:var(--danger);font-size:13px">{move || error.get()}</p>
                })}

                <button class="btn btn-primary" style="width:100%" disabled=move || busy.get() on:click=on_submit>
                    {move || if busy.get() { "Authenticating..." } else if is_register.get() { "Create Account" } else { "Sign In" }}
                </button>
            </div>
        </div>
    }
}

#[component]
pub fn DashboardView(ctx: AppCtx) -> impl IntoView {
    view! {
        <div>
            <div class="grid-4">
                <div class="card">
                    <div style="color:var(--muted);font-size:12px">"Projects"</div>
                    <div style="font-size:28px;font-weight:700">{move || ctx.projects.get().len()}</div>
                </div>
                <div class="card">
                    <div style="color:var(--muted);font-size:12px">"AR Experiences"</div>
                    <div style="font-size:28px;font-weight:700">{move || ctx.experiences.get().len()}</div>
                </div>
                <div class="card">
                    <div style="color:var(--muted);font-size:12px">"Latest Asset ID"</div>
                    <div style="font-size:13px;word-break:break-all">{move || {
                        let s = ctx.last_asset_id.get();
                        if s.is_empty() { "None yet".to_string() } else { s }
                    }}</div>
                </div>
                <div class="card">
                    <div style="color:var(--muted);font-size:12px">"Runtime Mode"</div>
                    <div style="font-size:14px;font-weight:600">"Rust + Leptos WASM"</div>
                </div>
            </div>

            <div class="card" style="margin-bottom:18px">
                <h3>"Quick Launch AR Creation Studios"</h3>
                <div style="display:flex;gap:10px;flex-wrap:wrap">
                    <button class="btn btn-primary" on:click=move |_| ctx.active_tab.set(StudioTab::UploadConvert)>"Upload / Optimize / Convert 3D"</button>
                    <button class="btn btn-primary" on:click=move |_| ctx.active_tab.set(StudioTab::ImageAndCapture)>"Image-to-3D / SfM / 3DGS"</button>
                    <button class="btn btn-primary" on:click=move |_| ctx.active_tab.set(StudioTab::Generators3d)>"AR Text / Logo / Photo / Portal"</button>
                    <button class="btn" on:click=move |_| ctx.active_tab.set(StudioTab::ExperienceEditor)>"AR Editor & WebXR Preview"</button>
                    <button class="btn" on:click=move |_| ctx.active_tab.set(StudioTab::QrDesigner)>"QR Designer"</button>
                </div>
            </div>

            <div class="card">
                <h3>"Independent Implementation Capabilities Status"</h3>
                <table class="table">
                    <thead>
                        <tr><th>"Feature"</th><th>"Status"</th><th>"Notes"</th></tr>
                    </thead>
                    <tbody>
                        <For
                            each=move || ctx.features.get()
                            key=|f| f.name.clone()
                            children=move |f| {
                                let badge_cls = if format!("{:?}", f.status).contains("Implemented") {
                                    "badge badge-ok"
                                } else {
                                    "badge badge-warn"
                                };
                                view! {
                                    <tr>
                                        <td><strong>{f.name}</strong></td>
                                        <td><span class=badge_cls>{format!("{:?}", f.status)}</span></td>
                                        <td style="color:var(--muted)">{f.notes}</td>
                                    </tr>
                                }
                            }
                        />
                    </tbody>
                </table>
            </div>
        </div>
    }
}

#[component]
pub fn ProjectsView(ctx: AppCtx) -> impl IntoView {
    let new_name = RwSignal::new(String::new());
    let new_desc = RwSignal::new(String::new());
    let share_email = RwSignal::new(String::new());
    let assets = RwSignal::new(Vec::<AssetRecord>::new());

    let load_assets = move |pid: String| {
        if pid.is_empty() {
            return;
        }
        spawn_local(async move {
            if let Ok(det) = api::get_project_detail(&pid).await {
                assets.set(det.assets);
            }
        });
    };

    Effect::new(move |_| {
        let pid = ctx.selected_project_id.get();
        load_assets(pid);
    });

    let on_create = move |_| {
        let name = new_name.get_untracked();
        let desc = new_desc.get_untracked();
        spawn_local(async move {
            match api::create_project(&name, &desc).await {
                Ok(p) => {
                    ctx.selected_project_id.set(p.id.clone());
                    ctx.banner.set(format!("Created project {}", p.name));
                    new_name.set(String::new());
                    new_desc.set(String::new());
                    ctx.refresh_workspace();
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    let on_share = move |_| {
        let pid = ctx.selected_project_id.get_untracked();
        let em = share_email.get_untracked();
        spawn_local(async move {
            match api::share_project(&pid, &em).await {
                Ok(_) => {
                    ctx.banner.set(format!("Shared project with {em}"));
                    share_email.set(String::new());
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"Create Project"</h3>
                <div class="field">
                    <label>"Project Name"</label>
                    <input type="text" placeholder="Product AR Launch" prop:value=move || new_name.get() on:input=move |e| new_name.set(event_target_value(&e)) />
                </div>
                <div class="field">
                    <label>"Description"</label>
                    <input type="text" placeholder="Spatial catalog models" prop:value=move || new_desc.get() on:input=move |e| new_desc.set(event_target_value(&e)) />
                </div>
                <button class="btn btn-primary" on:click=on_create>"Create Project"</button>

                <hr style="border-color:var(--border);margin:18px 0" />
                <h3>"Your Projects"</h3>
                <For
                    each=move || ctx.projects.get()
                    key=|p| p.id.clone()
                    children=move |p| {
                        let pid = p.id.clone();
                        let pid_cls = pid.clone();
                        let pid_txt = pid.clone();
                        let pid_btn = pid;
                        view! {
                            <div style="display:flex;justify-content:space-between;align-items:center;padding:8px 0;border-bottom:1px solid var(--border)">
                                <div>
                                    <strong>{p.name}</strong>
                                    <div style="font-size:12px;color:var(--muted)">{p.slug} " • " {p.visibility}</div>
                                </div>
                                <button
                                    class=move || if ctx.selected_project_id.get() == pid_cls { "btn btn-primary" } else { "btn" }
                                    on:click=move |_| ctx.selected_project_id.set(pid_btn.clone())
                                >
                                    {move || if ctx.selected_project_id.get() == pid_txt { "Active" } else { "Select" }}
                                </button>
                            </div>
                        }
                    }
                />
            </div>

            <div class="card">
                <h3>"Active Project Assets & Team Sharing"</h3>
                <div class="field">
                    <label>"Share Active Project by Collaborator Email"</label>
                    <div style="display:flex;gap:8px">
                        <input style="flex:1" type="email" placeholder="teammate@example.com" prop:value=move || share_email.get() on:input=move |e| share_email.set(event_target_value(&e)) />
                        <button class="btn" on:click=on_share>"Share"</button>
                    </div>
                </div>
                <table class="table">
                    <thead><tr><th>"File"</th><th>"Kind"</th><th>"Actions"</th></tr></thead>
                    <tbody>
                        <For
                            each=move || assets.get()
                            key=|a| a.id.clone()
                            children=move |a| {
                                let aid_p = a.id.clone();
                                let aid_u = a.id.clone();
                                let fname = a.filename.clone();
                                view! {
                                    <tr>
                                        <td>{a.filename}</td>
                                        <td><span class="badge">{a.asset_kind}</span></td>
                                        <td style="display:flex;gap:6px">
                                            <button class="btn" on:click=move |_| {
                                                ctx.last_asset_id.set(aid_p.clone());
                                                ctx.load_asset_into_preview(aid_p.clone(), fname.clone());
                                                ctx.active_tab.set(StudioTab::ExperienceEditor);
                                            }>"Preview"</button>
                                            <button class="btn" on:click=move |_| ctx.last_usdz_id.set(aid_u.clone())>"Set USDZ"</button>
                                        </td>
                                    </tr>
                                }
                            }
                        />
                    </tbody>
                </table>
            </div>
        </div>
    }
}
