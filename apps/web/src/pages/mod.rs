pub mod analytics_admin;
pub mod auth_dashboard;
pub mod experiences_qr;
pub mod studios;

use crate::api;
use crate::viewer::PreviewScene;
use ar_core::{ArExperienceRecord, FeatureParityEntry, ProjectRecord, UserSummary};
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab {
    Dashboard,
    Projects,
    UploadConvert,
    ImageAndCapture,
    Generators3d,
    ExperienceEditor,
    QrDesigner,
    AnalyticsDocs,
    SettingsAdmin,
}

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub user: RwSignal<Option<UserSummary>>,
    pub projects: RwSignal<Vec<ProjectRecord>>,
    pub experiences: RwSignal<Vec<ArExperienceRecord>>,
    pub features: RwSignal<Vec<FeatureParityEntry>>,
    pub selected_project_id: RwSignal<String>,
    pub selected_exp_id: RwSignal<String>,
    pub last_asset_id: RwSignal<String>,
    pub last_source_asset_id: RwSignal<String>,
    pub last_usdz_id: RwSignal<String>,
    pub last_job_id: RwSignal<String>,
    pub active_tab: RwSignal<StudioTab>,
    pub preview_scene: RwSignal<PreviewScene>,
    pub banner: RwSignal<String>,
    pub theme: RwSignal<String>,
}

impl AppCtx {
    pub fn new() -> Self {
        Self {
            user: RwSignal::new(None),
            projects: RwSignal::new(Vec::new()),
            experiences: RwSignal::new(Vec::new()),
            features: RwSignal::new(Vec::new()),
            selected_project_id: RwSignal::new(String::new()),
            selected_exp_id: RwSignal::new(String::new()),
            last_asset_id: RwSignal::new(String::new()),
            last_source_asset_id: RwSignal::new(String::new()),
            last_usdz_id: RwSignal::new(String::new()),
            last_job_id: RwSignal::new(String::new()),
            active_tab: RwSignal::new(StudioTab::Dashboard),
            preview_scene: RwSignal::new(PreviewScene::default()),
            banner: RwSignal::new(String::new()),
            theme: RwSignal::new(api::get_theme()),
        }
    }

    pub fn refresh_workspace(self) {
        spawn_local(async move {
            if let Ok(projs) = api::list_projects().await {
                if self.selected_project_id.get_untracked().is_empty()
                    && let Some(first) = projs.first()
                {
                    self.selected_project_id.set(first.id.clone());
                }
                self.projects.set(projs);
            }
            if let Ok(exps) = api::list_experiences().await {
                if self.selected_exp_id.get_untracked().is_empty()
                    && let Some(first) = exps.first()
                {
                    self.selected_exp_id.set(first.id.clone());
                }
                self.experiences.set(exps);
            }
            if let Ok(feats) = api::fetch_features().await {
                self.features.set(feats);
            }
        });
    }

    pub fn load_asset_into_preview(self, asset_id: String, label: String) {
        spawn_local(async move {
            match api::fetch_asset_detail(&asset_id).await {
                Ok(detail) => match api::fetch_asset_bytes(&detail.signed_download_url).await {
                    Ok(bytes) => match ar_mesh::load_mesh_bytes(&detail.asset.filename, &bytes) {
                        Ok(mut mesh) => {
                            mesh.normalize_to_unit_y_up(1.2);
                            self.preview_scene.update(|s| {
                                s.mesh = Some(mesh);
                                s.status_label = format!("{label} ({})", detail.asset.filename);
                            });
                            self.banner.set(format!(
                                "Loaded {} into WASM 3D preview",
                                detail.asset.filename
                            ));
                        }
                        Err(e) => {
                            self.banner.set(format!(
                                "Asset {} saved ({}); 3D preview note: {e}",
                                detail.asset.filename, detail.asset.id
                            ));
                        }
                    },
                    Err(e) => self.banner.set(format!("Asset fetch failed: {e}")),
                },
                Err(e) => self.banner.set(format!("Asset inspect failed: {e}")),
            }
        });
    }
}
