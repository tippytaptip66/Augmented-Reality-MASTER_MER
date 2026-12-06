use crate::{Database, DbPool, map_db_err};
use ar_core::{ArError, ArExperienceRecord, ArResult, QrCodeRecord, generate_short_slug};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsSummary {
    pub experience_id: String,
    pub total_scans: i64,
    pub total_ar_launches: i64,
    pub daily_series: Vec<DailyCount>,
    pub os_breakdown: Vec<FacetCount>,
    pub browser_breakdown: Vec<FacetCount>,
    pub event_breakdown: Vec<FacetCount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyCount {
    pub date: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacetCount {
    pub label: String,
    pub count: i64,
}

macro_rules! on_pool_exec {
    ($db:expr, $p:ident => $body:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $body,
            DbPool::Sqlite($p) => $body,
        }
    };
}

macro_rules! map_exp_row {
    ($r:expr) => {{
        let pw_hash: Option<String> = $r.get("access_password_hash");
        let live_str: String = $r.get("live_data_json");
        let scene_str: String = $r.get("scene_config_json");
        let retarget_str: String = $r.get("retargeting_config_json");
        (
            ArExperienceRecord {
                id: $r.get("id"),
                short_slug: $r.get("short_slug"),
                project_id: $r.get("project_id"),
                owner_id: $r.get("owner_id"),
                title: $r.get("title"),
                experience_type: $r.get("experience_type"),
                status: $r.get("status"),
                visibility: $r.get("visibility"),
                has_password: pw_hash.is_some(),
                primary_asset_id: $r.get("primary_asset_id"),
                usdz_asset_id: $r.get("usdz_asset_id"),
                stl_asset_id: $r.get("stl_asset_id"),
                live_data_json: serde_json::from_str(&live_str)
                    .unwrap_or_else(|_| serde_json::json!({})),
                scene_config_json: serde_json::from_str(&scene_str)
                    .unwrap_or_else(|_| serde_json::json!({})),
                retargeting_config_json: serde_json::from_str(&retarget_str)
                    .unwrap_or_else(|_| serde_json::json!({})),
                published_at: $r.get("published_at"),
                created_at: $r.get("created_at"),
                updated_at: $r.get("updated_at"),
            },
            pw_hash,
        )
    }};
}

impl Database {
    pub async fn create_experience(
        &self,
        owner_id: &str,
        project_id: &str,
        title: &str,
        experience_type: &str,
        primary_asset_id: Option<&str>,
        usdz_asset_id: Option<&str>,
        stl_asset_id: Option<&str>,
        scene_config: serde_json::Value,
    ) -> ArResult<ArExperienceRecord> {
        let id = Uuid::now_v7().to_string();
        let short_slug = generate_short_slug(9);
        let now = Utc::now();
        let scene_str = scene_config.to_string();

        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO ar_experiences (id, short_slug, project_id, owner_id, title, experience_type, status, visibility, primary_asset_id, usdz_asset_id, stl_asset_id, live_data_json, scene_config_json, retargeting_config_json, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 'draft', 'public', $7, $8, $9, '{}', $10, '{}', $11, $12)",
            )
            .bind(&id)
            .bind(&short_slug)
            .bind(project_id)
            .bind(owner_id)
            .bind(title)
            .bind(experience_type)
            .bind(primary_asset_id)
            .bind(usdz_asset_id)
            .bind(stl_asset_id)
            .bind(&scene_str)
            .bind(now)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });

        self.get_experience_for_user(&id, owner_id, false).await
    }

    pub async fn get_experience_for_user(
        &self,
        id: &str,
        requester_id: &str,
        is_admin: bool,
    ) -> ArResult<ArExperienceRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, short_slug, project_id, owner_id, title, experience_type, status, visibility, access_password_hash, primary_asset_id, usdz_asset_id, stl_asset_id, live_data_json, scene_config_json, retargeting_config_json, published_at, created_at, updated_at
                 FROM ar_experiences WHERE id = $1 AND ($3 OR owner_id = $2)",
            )
            .bind(id)
            .bind(requester_id)
            .bind(is_admin)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_exp_row!(r).0)
        })
        .ok_or_else(|| ArError::NotFound("experience not found".to_string()))?;
        Ok(item)
    }

    pub async fn list_experiences_for_user(
        &self,
        owner_id: &str,
    ) -> ArResult<Vec<ArExperienceRecord>> {
        let list = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, short_slug, project_id, owner_id, title, experience_type, status, visibility, access_password_hash, primary_asset_id, usdz_asset_id, stl_asset_id, live_data_json, scene_config_json, retargeting_config_json, published_at, created_at, updated_at
                 FROM ar_experiences WHERE owner_id = $1 ORDER BY updated_at DESC",
            )
            .bind(owner_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| map_exp_row!(r).0)
            .collect::<Vec<_>>()
        });
        Ok(list)
    }

    pub async fn resolve_public_experience(
        &self,
        id_or_slug: &str,
    ) -> ArResult<(ArExperienceRecord, Option<String>)> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, short_slug, project_id, owner_id, title, experience_type, status, visibility, access_password_hash, primary_asset_id, usdz_asset_id, stl_asset_id, live_data_json, scene_config_json, retargeting_config_json, published_at, created_at, updated_at
                 FROM ar_experiences WHERE (id = $1 OR short_slug = $1) AND status = 'published'",
            )
            .bind(id_or_slug)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_exp_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("published AR experience not found".to_string()))?;
        Ok(item)
    }

    pub async fn update_experience_for_owner(
        &self,
        id: &str,
        owner_id: &str,
        title: Option<&str>,
        visibility: Option<&str>,
        primary_asset_id: Option<&str>,
        usdz_asset_id: Option<&str>,
        scene_config: Option<serde_json::Value>,
        retargeting_config: Option<serde_json::Value>,
        access_password_hash: Option<Option<&str>>,
    ) -> ArResult<ArExperienceRecord> {
        let cur = self.get_experience_for_user(id, owner_id, false).await?;
        let next_title = title.unwrap_or(&cur.title);
        let next_vis = visibility.unwrap_or(&cur.visibility);
        let next_primary = primary_asset_id.or(cur.primary_asset_id.as_deref());
        let next_usdz = usdz_asset_id.or(cur.usdz_asset_id.as_deref());
        let next_scene = scene_config.unwrap_or(cur.scene_config_json).to_string();
        let next_retarget = retargeting_config
            .unwrap_or(cur.retargeting_config_json)
            .to_string();
        let now = Utc::now();

        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE ar_experiences SET title = $1, visibility = $2, primary_asset_id = $3, usdz_asset_id = $4, scene_config_json = $5, retargeting_config_json = $6, updated_at = $7
                 WHERE id = $8 AND owner_id = $9",
            )
            .bind(next_title)
            .bind(next_vis)
            .bind(next_primary)
            .bind(next_usdz)
            .bind(&next_scene)
            .bind(&next_retarget)
            .bind(now)
            .bind(id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;

            if let Some(pw) = access_password_hash {
                sqlx::query("UPDATE ar_experiences SET access_password_hash = $1 WHERE id = $2 AND owner_id = $3")
                    .bind(pw)
                    .bind(id)
                    .bind(owner_id)
                    .execute(pool)
                    .await
                    .map_err(map_db_err)?;
            }
        });

        self.get_experience_for_user(id, owner_id, false).await
    }

    pub async fn update_experience_live_data(
        &self,
        id: &str,
        owner_id: &str,
        live_data: serde_json::Value,
    ) -> ArResult<ArExperienceRecord> {
        let now = Utc::now();
        let data_str = live_data.to_string();
        let affected = on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE ar_experiences SET live_data_json = $1, updated_at = $2 WHERE id = $3 AND owner_id = $4",
            )
            .bind(&data_str)
            .bind(now)
            .bind(id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?
            .rows_affected()
        });
        if affected == 0 {
            return Err(ArError::NotFound(
                "experience not found or access denied".to_string(),
            ));
        }
        self.get_experience_for_user(id, owner_id, false).await
    }

    pub async fn publish_experience(
        &self,
        id: &str,
        owner_id: &str,
    ) -> ArResult<ArExperienceRecord> {
        let cur = self.get_experience_for_user(id, owner_id, false).await?;
        let now = Utc::now();
        let ver_id = Uuid::now_v7().to_string();
        let scene_str = cur.scene_config_json.to_string();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            let max_ver: i32 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(version_number), 0) FROM experience_versions WHERE experience_id = $1",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO experience_versions (id, experience_id, version_number, primary_asset_id, scene_config_json, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&ver_id)
            .bind(id)
            .bind(max_ver + 1)
            .bind(&cur.primary_asset_id)
            .bind(&scene_str)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "UPDATE ar_experiences SET status = 'published', published_at = COALESCE(published_at, $1), updated_at = $1
                 WHERE id = $2 AND owner_id = $3",
            )
            .bind(now)
            .bind(id)
            .bind(owner_id)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            tx.commit().await.map_err(map_db_err)?;
        });

        self.get_experience_for_user(id, owner_id, false).await
    }

    pub async fn create_qr_code(
        &self,
        experience_id: &str,
        owner_id: &str,
        target_url: &str,
        ec_level: &str,
        fg_color: &str,
        bg_color: &str,
        logo_asset_id: Option<&str>,
        svg_asset_id: Option<&str>,
        png_asset_id: Option<&str>,
    ) -> ArResult<QrCodeRecord> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO qr_codes (id, experience_id, owner_id, target_url, ec_level, fg_color, bg_color, logo_asset_id, svg_asset_id, png_asset_id, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(&id)
            .bind(experience_id)
            .bind(owner_id)
            .bind(target_url)
            .bind(ec_level)
            .bind(fg_color)
            .bind(bg_color)
            .bind(logo_asset_id)
            .bind(svg_asset_id)
            .bind(png_asset_id)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        self.get_qr_code(&id, owner_id, false).await
    }

    pub async fn get_qr_code(
        &self,
        id: &str,
        requester_id: &str,
        is_admin: bool,
    ) -> ArResult<QrCodeRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, experience_id, owner_id, target_url, ec_level, fg_color, bg_color, logo_asset_id, svg_asset_id, png_asset_id, created_at
                 FROM qr_codes WHERE id = $1 AND ($3 OR owner_id = $2)",
            )
            .bind(id)
            .bind(requester_id)
            .bind(is_admin)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| QrCodeRecord {
                id: r.get("id"),
                experience_id: r.get("experience_id"),
                owner_id: r.get("owner_id"),
                target_url: r.get("target_url"),
                ec_level: r.get("ec_level"),
                fg_color: r.get("fg_color"),
                bg_color: r.get("bg_color"),
                logo_asset_id: r.get("logo_asset_id"),
                svg_asset_id: r.get("svg_asset_id"),
                png_asset_id: r.get("png_asset_id"),
                created_at: r.get("created_at"),
            })
        })
        .ok_or_else(|| ArError::NotFound("QR code not found".to_string()))?;
        Ok(item)
    }

    pub async fn record_analytics_event(
        &self,
        experience_id: &str,
        qr_code_id: Option<&str>,
        event_type: &str,
        os_family: &str,
        browser_family: &str,
        device_type: &str,
        country_code: &str,
        ip_hash: &str,
        referrer_domain: &str,
    ) -> ArResult<()> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO analytics_events (id, experience_id, qr_code_id, event_type, os_family, browser_family, device_type, country_code, ip_hash, referrer_domain, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(&id)
            .bind(experience_id)
            .bind(qr_code_id)
            .bind(event_type)
            .bind(os_family)
            .bind(browser_family)
            .bind(device_type)
            .bind(country_code)
            .bind(ip_hash)
            .bind(referrer_domain)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn get_analytics_summary(&self, experience_id: &str) -> ArResult<AnalyticsSummary> {
        let tuples = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT event_type, os_family, browser_family, created_at
                 FROM analytics_events WHERE experience_id = $1 ORDER BY created_at ASC",
            )
            .bind(experience_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| {
                (
                    r.get::<String, _>("event_type"),
                    r.get::<String, _>("os_family"),
                    r.get::<String, _>("browser_family"),
                    r.get::<DateTime<Utc>, _>("created_at"),
                )
            })
            .collect::<Vec<_>>()
        });

        use std::collections::BTreeMap;
        let mut total_scans = 0_i64;
        let mut total_ar_launches = 0_i64;
        let mut daily: BTreeMap<String, i64> = BTreeMap::new();
        let mut os_map: BTreeMap<String, i64> = BTreeMap::new();
        let mut browser_map: BTreeMap<String, i64> = BTreeMap::new();
        let mut event_map: BTreeMap<String, i64> = BTreeMap::new();

        for (et, os, br, ts) in tuples {
            let day = ts.format("%Y-%m-%d").to_string();
            if et == "qr_scan" || et == "viewer_open" {
                total_scans += 1;
            }
            if et == "ar_launch" {
                total_ar_launches += 1;
            }
            *daily.entry(day).or_default() += 1;
            *os_map.entry(os).or_default() += 1;
            *browser_map.entry(br).or_default() += 1;
            *event_map.entry(et).or_default() += 1;
        }

        Ok(AnalyticsSummary {
            experience_id: experience_id.to_string(),
            total_scans,
            total_ar_launches,
            daily_series: daily
                .into_iter()
                .map(|(date, count)| DailyCount { date, count })
                .collect(),
            os_breakdown: os_map
                .into_iter()
                .map(|(label, count)| FacetCount { label, count })
                .collect(),
            browser_breakdown: browser_map
                .into_iter()
                .map(|(label, count)| FacetCount { label, count })
                .collect(),
            event_breakdown: event_map
                .into_iter()
                .map(|(label, count)| FacetCount { label, count })
                .collect(),
        })
    }
}
