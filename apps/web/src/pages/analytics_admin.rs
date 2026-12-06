use crate::api::{self, AdminOverviewDto, AnalyticsSummaryDto, ApiKeyDto};
use crate::pages::AppCtx;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

#[component]
pub fn AnalyticsDocsView(ctx: AppCtx) -> impl IntoView {
    let summary = RwSignal::new(Option::<AnalyticsSummaryDto>::None);

    let load_stats = move |_| {
        let eid = ctx.selected_exp_id.get_untracked();
        if eid.is_empty() {
            return;
        }
        spawn_local(async move {
            match api::fetch_analytics(&eid).await {
                Ok(s) => summary.set(Some(s)),
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:12px">
                    <h3 style="margin:0">"Privacy-Preserving Analytics"</h3>
                    <button class="btn btn-primary" on:click=load_stats>"Refresh Analytics"</button>
                </div>
                {move || {
                    let eid = ctx.selected_exp_id.get();
                    (!eid.is_empty()).then(|| view! {
                        <div style="margin-bottom:12px;display:flex;gap:8px">
                            <a class="btn" href=format!("/api/v1/analytics/experiences/{eid}/export?format=csv") target="_blank">"Export CSV"</a>
                            <a class="btn" href=format!("/api/v1/analytics/experiences/{eid}/export?format=json") target="_blank">"Export JSON"</a>
                        </div>
                    })
                }}
                {move || match summary.get() {
                    None => view! { <p style="color:var(--muted)">"Select an experience and click Refresh Analytics."</p> }.into_any(),
                    Some(s) => {
                        let max_os = s.os_breakdown.iter().map(|o| o.count).max().unwrap_or(1).max(1);
                        view! {
                            <div>
                                <p><strong>"Total Scans/Views: "</strong>{s.total_scans}" | "<strong>"AR Launches: "</strong>{s.total_ar_launches}</p>
                                <h4>"OS Breakdown"</h4>
                                <For
                                    each=move || s.os_breakdown.clone()
                                    key=|o| o.label.clone()
                                    children=move |o| {
                                        let pct = ((o.count as f64 / max_os as f64) * 100.0).round() as u32;
                                        view! {
                                            <div class="bar-row">
                                                <span>{o.label}</span>
                                                <div class="bar-track"><div class="bar-fill" style=format!("width:{pct}%")></div></div>
                                                <span>{o.count}</span>
                                            </div>
                                        }
                                    }
                                />
                            </div>
                        }.into_any()
                    }
                }}
            </div>

            <div class="card">
                <h3>"Developer REST & OpenAPI Access"</h3>
                <p style="color:var(--muted);font-size:13px">"Interactive OpenAPI 3.1 spec is hosted directly by the Rust Axum server:"</p>
                <div style="display:flex;gap:10px;margin-bottom:12px">
                    <a class="btn btn-primary" href="/docs" target="_blank">"Open API Docs (/docs)"</a>
                    <a class="btn" href="/api/v1/openapi.json" target="_blank">"OpenAPI JSON"</a>
                    <a class="btn" href="/metrics" target="_blank">"Prometheus /metrics"</a>
                </div>
                <pre>{"curl -X POST http://127.0.0.1:8080/api/v1/generate/text \\\n  -H \"X-API-Key: ark_...\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{\"text\": \"HELLO AR\"}'"}</pre>
            </div>
        </div>
    }
}

#[component]
pub fn SettingsAdminView(ctx: AppCtx) -> impl IntoView {
    let display_name = RwSignal::new(String::new());
    let key_name = RwSignal::new("cli-automation".to_string());
    let created_key = RwSignal::new(String::new());
    let keys = RwSignal::new(Vec::<ApiKeyDto>::new());
    let admin_ov = RwSignal::new(Option::<AdminOverviewDto>::None);

    Effect::new(move |_| {
        spawn_local(async move {
            if let Ok(list) = api::list_api_keys().await {
                keys.set(list);
            }
            if let Ok(ov) = api::fetch_admin_overview().await {
                admin_ov.set(Some(ov));
            }
        });
    });

    let toggle_theme = move |_| {
        let next = if ctx.theme.get_untracked() == "dark" {
            "light"
        } else {
            "dark"
        };
        api::set_theme(next);
        ctx.theme.set(next.to_string());
    };

    let save_name = move |_| {
        let nm = display_name.get_untracked();
        spawn_local(async move {
            match api::update_display_name(&nm).await {
                Ok(u) => {
                    ctx.user.set(Some(u));
                    ctx.banner.set("Display name updated".into());
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    let gen_key = move |_| {
        let kn = key_name.get_untracked();
        spawn_local(async move {
            match api::create_api_key(&kn).await {
                Ok(v) => {
                    if let Some(pk) = v.get("plaintext_key").and_then(|s| s.as_str()) {
                        created_key.set(pk.to_string());
                    }
                    if let Ok(list) = api::list_api_keys().await {
                        keys.set(list);
                    }
                }
                Err(e) => ctx.banner.set(e),
            }
        });
    };

    view! {
        <div class="grid-2">
            <div class="card">
                <h3>"User Settings & API Keys"</h3>
                <div style="margin-bottom:14px">
                    <button class="btn" on:click=toggle_theme>
                        {move || format!("Theme: {} (Click to Toggle)", ctx.theme.get())}
                    </button>
                </div>
                <div class="field">
                    <label>"Update Display Name"</label>
                    <div style="display:flex;gap:8px">
                        <input style="flex:1" type="text" placeholder="Studio Creator" prop:value=move || display_name.get() on:input=move |e| display_name.set(event_target_value(&e)) />
                        <button class="btn" on:click=save_name>"Save"</button>
                    </div>
                </div>
                <hr style="border-color:var(--border);margin:14px 0" />
                <div class="field">
                    <label>"New API Key Name"</label>
                    <div style="display:flex;gap:8px">
                        <input style="flex:1" type="text" prop:value=move || key_name.get() on:input=move |e| key_name.set(event_target_value(&e)) />
                        <button class="btn btn-primary" on:click=gen_key>"Issue Key"</button>
                    </div>
                </div>
                {move || (!created_key.get().is_empty()).then(|| view! {
                    <pre>{move || format!("Copy plaintext key now (shown once):\n{}", created_key.get())}</pre>
                })}
                <For
                    each=move || keys.get()
                    key=|k| k.id.clone()
                    children=move |k| view! {
                        <div style="font-size:13px;padding:6px 0;border-bottom:1px solid var(--border)">
                            <strong>{k.name}</strong> " • prefix " <code>{k.key_prefix}</code>
                        </div>
                    }
                />
            </div>

            <div class="card">
                <h3>"Admin Diagnostics & AI Model Registry"</h3>
                {move || match admin_ov.get() {
                    Some(ov) => view! {
                        <pre>{serde_json::to_string_pretty(&ov).unwrap_or_default()}</pre>
                    }.into_any(),
                    None => view! {
                        <p style="color:var(--muted)">"Admin role required for system-wide counts & audit logs."</p>
                    }.into_any(),
                }}
            </div>
        </div>
    }
}
