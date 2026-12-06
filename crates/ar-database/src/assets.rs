use crate::{Database, DbPool, map_db_err};
use ar_core::{ArError, ArResult, AssetRecord, ModelManifestEntry};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadSessionRow {
    pub id: String,
    pub owner_id: String,
    pub project_id: Option<String>,
    pub filename: String,
    pub asset_kind: String,
    pub mime_type: String,
    pub expected_bytes: i64,
    pub received_bytes: i64,
    pub chunk_size: i64,
    pub completed_chunks: Vec<usize>,
    pub sha256_expected: Option<String>,
    pub status: String,
    pub resulting_asset_id: Option<String>,
    pub expires_at: DateTime<Utc>,
}

macro_rules! on_pool_exec {
    ($db:expr, $p:ident => $body:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $body,
            DbPool::Sqlite($p) => $body,
        }
    };
}

macro_rules! map_asset_row {
    ($r:expr) => {
        AssetRecord {
            id: $r.get("id"),
            owner_id: $r.get("owner_id"),
            project_id: $r.get("project_id"),
            filename: $r.get("filename"),
            asset_kind: $r.get("asset_kind"),
            mime_type: $r.get("mime_type"),
            sha256: $r.get("sha256"),
            byte_size: $r.get("byte_size"),
            storage_key: $r.get("storage_key"),
            status: $r.get("status"),
            created_at: $r.get("created_at"),
        }
    };
}

impl Database {
    pub async fn find_asset_by_sha256_for_owner(
        &self,
        owner_id: &str,
        sha256: &str,
    ) -> ArResult<Option<AssetRecord>> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, filename, asset_kind, mime_type, sha256, byte_size, storage_key, status, created_at
                 FROM assets WHERE owner_id = $1 AND sha256 = $2 LIMIT 1",
            )
            .bind(owner_id)
            .bind(sha256)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_asset_row!(r))
        });
        Ok(item)
    }

    pub async fn find_any_storage_key_by_sha256(&self, sha256: &str) -> ArResult<Option<String>> {
        let key: Option<String> = on_pool_exec!(self, pool => {
            sqlx::query_scalar("SELECT storage_key FROM assets WHERE sha256 = $1 LIMIT 1")
                .bind(sha256)
                .fetch_optional(pool)
                .await
                .map_err(map_db_err)?
        });
        Ok(key)
    }

    pub async fn create_asset(
        &self,
        owner_id: &str,
        project_id: Option<&str>,
        filename: &str,
        asset_kind: &str,
        mime_type: &str,
        sha256: &str,
        byte_size: i64,
        storage_key: &str,
    ) -> ArResult<AssetRecord> {
        let id = Uuid::now_v7().to_string();
        let ver_id = Uuid::now_v7().to_string();
        let now = Utc::now();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO assets (id, owner_id, project_id, filename, asset_kind, mime_type, sha256, byte_size, storage_key, status, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'ready', $10)",
            )
            .bind(&id)
            .bind(owner_id)
            .bind(project_id)
            .bind(filename)
            .bind(asset_kind)
            .bind(mime_type)
            .bind(sha256)
            .bind(byte_size)
            .bind(storage_key)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO asset_versions (id, asset_id, version_number, sha256, byte_size, storage_key, created_at)
                 VALUES ($1, $2, 1, $3, $4, $5, $6)",
            )
            .bind(&ver_id)
            .bind(&id)
            .bind(sha256)
            .bind(byte_size)
            .bind(storage_key)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;
            tx.commit().await.map_err(map_db_err)?;
        });

        Ok(AssetRecord {
            id,
            owner_id: owner_id.to_string(),
            project_id: project_id.map(|s| s.to_string()),
            filename: filename.to_string(),
            asset_kind: asset_kind.to_string(),
            mime_type: mime_type.to_string(),
            sha256: sha256.to_string(),
            byte_size,
            storage_key: storage_key.to_string(),
            status: "ready".to_string(),
            created_at: now,
        })
    }

    pub async fn get_asset_for_user(
        &self,
        asset_id: &str,
        requester_id: &str,
        is_admin: bool,
    ) -> ArResult<AssetRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, filename, asset_kind, mime_type, sha256, byte_size, storage_key, status, created_at
                 FROM assets WHERE id = $1 AND ($3 OR owner_id = $2)",
            )
            .bind(asset_id)
            .bind(requester_id)
            .bind(is_admin)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_asset_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("asset not found or access denied".to_string()))?;
        Ok(item)
    }

    pub async fn get_asset_internal(&self, asset_id: &str) -> ArResult<AssetRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, filename, asset_kind, mime_type, sha256, byte_size, storage_key, status, created_at
                 FROM assets WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_asset_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("asset not found".to_string()))?;
        Ok(item)
    }

    pub async fn list_assets_for_project(
        &self,
        project_id: &str,
        owner_id: &str,
    ) -> ArResult<Vec<AssetRecord>> {
        let list = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, filename, asset_kind, mime_type, sha256, byte_size, storage_key, status, created_at
                 FROM assets WHERE project_id = $1 AND owner_id = $2 ORDER BY created_at DESC",
            )
            .bind(project_id)
            .bind(owner_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| map_asset_row!(r))
            .collect::<Vec<_>>()
        });
        Ok(list)
    }

    pub async fn delete_asset_for_owner(
        &self,
        asset_id: &str,
        owner_id: &str,
    ) -> ArResult<AssetRecord> {
        let asset = self.get_asset_for_user(asset_id, owner_id, false).await?;
        on_pool_exec!(self, pool => {
            sqlx::query("DELETE FROM assets WHERE id = $1 AND owner_id = $2")
                .bind(asset_id)
                .bind(owner_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?;
        });
        Ok(asset)
    }

    pub async fn count_storage_key_refs(&self, storage_key: &str) -> ArResult<i64> {
        let count: i64 = on_pool_exec!(self, pool => {
            sqlx::query_scalar("SELECT COUNT(*) FROM assets WHERE storage_key = $1")
                .bind(storage_key)
                .fetch_one(pool)
                .await
                .map_err(map_db_err)?
        });
        Ok(count)
    }

    pub async fn create_upload_session(
        &self,
        owner_id: &str,
        project_id: Option<&str>,
        filename: &str,
        asset_kind: &str,
        mime_type: &str,
        expected_bytes: i64,
        chunk_size: i64,
        sha256_expected: Option<&str>,
    ) -> ArResult<UploadSessionRow> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let expires_at = now + chrono::Duration::hours(24);
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO uploads (id, owner_id, project_id, filename, asset_kind, mime_type, expected_bytes, received_bytes, chunk_size, completed_chunks_json, sha256_expected, status, expires_at, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 0, $8, '[]', $9, 'initiated', $10, $11)",
            )
            .bind(&id)
            .bind(owner_id)
            .bind(project_id)
            .bind(filename)
            .bind(asset_kind)
            .bind(mime_type)
            .bind(expected_bytes)
            .bind(chunk_size)
            .bind(sha256_expected)
            .bind(expires_at)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(UploadSessionRow {
            id,
            owner_id: owner_id.to_string(),
            project_id: project_id.map(|s| s.to_string()),
            filename: filename.to_string(),
            asset_kind: asset_kind.to_string(),
            mime_type: mime_type.to_string(),
            expected_bytes,
            received_bytes: 0,
            chunk_size,
            completed_chunks: vec![],
            sha256_expected: sha256_expected.map(|s| s.to_string()),
            status: "initiated".to_string(),
            resulting_asset_id: None,
            expires_at,
        })
    }

    pub async fn get_upload_session(
        &self,
        upload_id: &str,
        owner_id: &str,
    ) -> ArResult<UploadSessionRow> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, filename, asset_kind, mime_type, expected_bytes, received_bytes, chunk_size, completed_chunks_json, sha256_expected, status, resulting_asset_id, expires_at
                 FROM uploads WHERE id = $1 AND owner_id = $2",
            )
            .bind(upload_id)
            .bind(owner_id)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|row| {
                let chunks_str: String = row.get("completed_chunks_json");
                let completed_chunks: Vec<usize> = serde_json::from_str(&chunks_str).unwrap_or_default();
                UploadSessionRow {
                    id: row.get("id"),
                    owner_id: row.get("owner_id"),
                    project_id: row.get("project_id"),
                    filename: row.get("filename"),
                    asset_kind: row.get("asset_kind"),
                    mime_type: row.get("mime_type"),
                    expected_bytes: row.get("expected_bytes"),
                    received_bytes: row.get("received_bytes"),
                    chunk_size: row.get("chunk_size"),
                    completed_chunks,
                    sha256_expected: row.get("sha256_expected"),
                    status: row.get("status"),
                    resulting_asset_id: row.get("resulting_asset_id"),
                    expires_at: row.get("expires_at"),
                }
            })
        })
        .ok_or_else(|| ArError::NotFound("upload session not found".to_string()))?;
        Ok(item)
    }

    pub async fn mark_upload_chunk(
        &self,
        upload_id: &str,
        owner_id: &str,
        chunk_idx: usize,
        chunk_bytes: i64,
    ) -> ArResult<UploadSessionRow> {
        let mut session = self.get_upload_session(upload_id, owner_id).await?;
        if !session.completed_chunks.contains(&chunk_idx) {
            session.completed_chunks.push(chunk_idx);
            session.completed_chunks.sort_unstable();
            session.received_bytes += chunk_bytes;
        }
        let chunks_json =
            serde_json::to_string(&session.completed_chunks).unwrap_or_else(|_| "[]".to_string());
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE uploads SET received_bytes = $1, completed_chunks_json = $2, status = 'uploading'
                 WHERE id = $3 AND owner_id = $4",
            )
            .bind(session.received_bytes)
            .bind(&chunks_json)
            .bind(upload_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        session.status = "uploading".to_string();
        Ok(session)
    }

    pub async fn complete_upload_session(
        &self,
        upload_id: &str,
        owner_id: &str,
        asset_id: &str,
    ) -> ArResult<()> {
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE uploads SET status = 'completed', resulting_asset_id = $1 WHERE id = $2 AND owner_id = $3",
            )
            .bind(asset_id)
            .bind(upload_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(())
    }

    pub async fn record_model_metadata(
        &self,
        owner_id: &str,
        project_id: Option<&str>,
        name: &str,
        source_format: &str,
        vertex_count: i32,
        triangle_count: i32,
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
        has_uvs: bool,
        glb_asset_id: Option<&str>,
        usdz_asset_id: Option<&str>,
        stl_asset_id: Option<&str>,
    ) -> ArResult<String> {
        let model_id = Uuid::now_v7().to_string();
        let ver_id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let min_json = serde_json::to_string(&bounds_min).unwrap();
        let max_json = serde_json::to_string(&bounds_max).unwrap();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO models (id, owner_id, project_id, name, source_format, vertex_count, triangle_count, bounds_min_json, bounds_max_json, has_uvs, has_animations, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            )
            .bind(&model_id)
            .bind(owner_id)
            .bind(project_id)
            .bind(name)
            .bind(source_format)
            .bind(vertex_count)
            .bind(triangle_count)
            .bind(&min_json)
            .bind(&max_json)
            .bind(has_uvs)
            .bind(false)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO model_versions (id, model_id, version_number, glb_asset_id, usdz_asset_id, stl_asset_id, lod_level, triangle_count, created_at)
                 VALUES ($1, $2, 1, $3, $4, $5, 0, $6, $7)",
            )
            .bind(&ver_id)
            .bind(&model_id)
            .bind(glb_asset_id)
            .bind(usdz_asset_id)
            .bind(stl_asset_id)
            .bind(triangle_count)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            tx.commit().await.map_err(map_db_err)?;
        });

        Ok(model_id)
    }

    pub async fn upsert_model_registry_entry(
        &self,
        entry: &ModelManifestEntry,
        is_verified: bool,
    ) -> ArResult<String> {
        let id = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("{}:{}", entry.name, entry.version).as_bytes(),
        )
        .to_string();
        let now = Utc::now();
        let input_shape = serde_json::to_string(&entry.input_shape).unwrap();
        let output_shape = serde_json::to_string(&entry.output_shape).unwrap();
        let manifest = serde_json::to_string(entry).unwrap();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO model_registry (id, name, version, architecture, task, license, source_repo, weights_sha256, input_shape_json, output_shape_json, dtype, runtime, manifest_json, is_verified, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
                 ON CONFLICT (name, version) DO UPDATE SET
                   weights_sha256 = excluded.weights_sha256,
                   manifest_json = excluded.manifest_json,
                   is_verified = excluded.is_verified",
            )
            .bind(&id)
            .bind(&entry.name)
            .bind(&entry.version)
            .bind(&entry.architecture)
            .bind(&entry.task)
            .bind(&entry.license)
            .bind(&entry.source_repo)
            .bind(&entry.weights_sha256)
            .bind(&input_shape)
            .bind(&output_shape)
            .bind(&entry.dtype)
            .bind(&entry.runtime)
            .bind(&manifest)
            .bind(is_verified)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(id)
    }
}
