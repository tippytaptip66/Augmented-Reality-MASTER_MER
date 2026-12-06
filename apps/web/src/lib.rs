pub mod api;
pub mod pages;
pub mod viewer;

use crate::pages::analytics_admin::{AnalyticsDocsView, SettingsAdminView};
use crate::pages::auth_dashboard::{AuthView, DashboardView, ProjectsView};
use crate::pages::experiences_qr::{ExperienceEditorView, QrDesignerView};
use crate::pages::studios::{Generators3dStudio, ImageAndCaptureStudio, UploadConvertStudio};
use crate::pages::{AppCtx, StudioTab};
use leptos::mount::mount_to_body;
use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn App() -> impl IntoView {
    let ctx = AppCtx::new();
    api::set_theme(&ctx.theme.get_untracked());

    Effect::new(move |_| {
        if api::get_stored_token().is_some() && ctx.user.get_untracked().is_none() {
            spawn_local(async move {
                match api::fetch_me().await {
                    Ok(u) => {
                        ctx.user.set(Some(u));
                        ctx.refresh_workspace();
                    }
                    Err(_) => api::set_stored_token(None),
                }
            });
        }
    });

    let nav_item = move |tab: StudioTab, label: &'static str| {
        view! {
            <button
                class=move || if ctx.active_tab.get() == tab { "nav-btn active" } else { "nav-btn" }
                on:click=move |_| ctx.active_tab.set(tab)
            >{label}</button>
        }
    };

    view! {
        {move || match ctx.user.get() {
            None => view! { <AuthView ctx=ctx /> }.into_any(),
            Some(user) => view! {
                <div class="app-shell">
                    <aside class="sidebar">
                        <div class="brand">
                            <span>"AR Studio"</span>
                            <span class="badge badge-ok">"RUST WASM"</span>
                        </div>
                        {nav_item(StudioTab::Dashboard, "Dashboard")}
                        {nav_item(StudioTab::Projects, "Projects & Assets")}
                        {nav_item(StudioTab::UploadConvert, "Upload / Convert / QEM")}
                        {nav_item(StudioTab::ImageAndCapture, "Image-3D / SfM / 3DGS")}
                        {nav_item(StudioTab::Generators3d, "Text / Logo / Photo / Portal")}
                        {nav_item(StudioTab::ExperienceEditor, "3D Viewer & AR Editor")}
                        {nav_item(StudioTab::QrDesigner, "QR Designer")}
                        {nav_item(StudioTab::AnalyticsDocs, "Analytics & API Docs")}
                        {nav_item(StudioTab::SettingsAdmin, "Settings & Admin")}
                        <div style="margin-top:auto;padding-top:14px;border-top:1px solid var(--border)">
                            <div style="font-size:12px;color:var(--muted);margin-bottom:8px">{user.email}</div>
                            <button class="btn" style="width:100%" on:click=move |_| {
                                api::set_stored_token(None);
                                ctx.user.set(None);
                            }>"Sign Out"</button>
                        </div>
                    </aside>
                    <main class="main-area">
                        <div class="topbar">
                            <h2 style="margin:0">"Independent Self-Hostable AR Platform"</h2>
                            {move || (!ctx.banner.get().is_empty()).then(|| view! {
                                <span class="badge badge-ok">{move || ctx.banner.get()}</span>
                            })}
                        </div>
                        {move || match ctx.active_tab.get() {
                            StudioTab::Dashboard => view! { <DashboardView ctx=ctx /> }.into_any(),
                            StudioTab::Projects => view! { <ProjectsView ctx=ctx /> }.into_any(),
                            StudioTab::UploadConvert => view! { <UploadConvertStudio ctx=ctx /> }.into_any(),
                            StudioTab::ImageAndCapture => view! { <ImageAndCaptureStudio ctx=ctx /> }.into_any(),
                            StudioTab::Generators3d => view! { <Generators3dStudio ctx=ctx /> }.into_any(),
                            StudioTab::ExperienceEditor => view! { <ExperienceEditorView ctx=ctx /> }.into_any(),
                            StudioTab::QrDesigner => view! { <QrDesignerView ctx=ctx /> }.into_any(),
                            StudioTab::AnalyticsDocs => view! { <AnalyticsDocsView ctx=ctx /> }.into_any(),
                            StudioTab::SettingsAdmin => view! { <SettingsAdminView ctx=ctx /> }.into_any(),
                        }}
                    </main>
                </div>
            }.into_any(),
        }}
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}
