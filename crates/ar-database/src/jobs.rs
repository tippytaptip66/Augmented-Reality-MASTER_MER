use crate::{Database, DbPool, map_db_err};
use ar_core::{ArError, ArResult, GenerationJobRecord, JobEventRecord};
use chrono::Utc;
use sqlx::Row;
use uuid::Uuid;

macro_rules! on_pool_exec {
    ($db:expr, $p:ident => $body:expr) => {
        match $db.pool() {
            DbPool::Postgres($p) => $body,
            DbPool::Sqlite($p) => $body,
        }
    };
}

macro_rules! map_job_row {
    ($r:expr) => {{
        let in_str: String = $r.get("input_payload_json");
        let out_str: Option<String> = $r.get("output_payload_json");
        GenerationJobRecord {
            id: $r.get("id"),
            owner_id: $r.get("owner_id"),
            project_id: $r.get("project_id"),
            experience_id: $r.get("experience_id"),
            job_type: $r.get("job_type"),
            priority: $r.get("priority"),
            status: $r.get("status"),
            idempotency_key: $r.get("idempotency_key"),
            input_payload_json: serde_json::from_str(&in_str)
                .unwrap_or_else(|_| serde_json::json!({})),
            output_payload_json: out_str.and_then(|s| serde_json::from_str(&s).ok()),
            progress_pct: $r.get("progress_pct"),
            error_message: $r.get("error_message"),
            cancel_requested: $r.get("cancel_requested"),
            created_at: $r.get("created_at"),
            started_at: $r.get("started_at"),
            finished_at: $r.get("finished_at"),
        }
    }};
}

impl Database {
    pub async fn enqueue_generation_job(
        &self,
        owner_id: &str,
        project_id: Option<&str>,
        experience_id: Option<&str>,
        job_type: &str,
        priority: i16,
        idempotency_key: Option<&str>,
        input_payload: serde_json::Value,
    ) -> ArResult<GenerationJobRecord> {
        if let Some(key) = idempotency_key {
            let existing = on_pool_exec!(self, pool => {
                sqlx::query(
                    "SELECT id, owner_id, project_id, experience_id, job_type, priority, status, idempotency_key, input_payload_json, output_payload_json, progress_pct, error_message, cancel_requested, created_at, started_at, finished_at
                     FROM generation_jobs WHERE owner_id = $1 AND idempotency_key = $2",
                )
                .bind(owner_id)
                .bind(key)
                .fetch_optional(pool)
                .await
                .map_err(map_db_err)?
                .map(|r| map_job_row!(r))
            });
            if let Some(job) = existing {
                return Ok(job);
            }
        }

        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        let payload_str = input_payload.to_string();

        on_pool_exec!(self, pool => {
            let mut tx = pool.begin().await.map_err(map_db_err)?;
            sqlx::query(
                "INSERT INTO generation_jobs (id, owner_id, project_id, experience_id, job_type, priority, status, idempotency_key, input_payload_json, progress_pct, cancel_requested, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 'queued', $7, $8, 0, $9, $10)",
            )
            .bind(&id)
            .bind(owner_id)
            .bind(project_id)
            .bind(experience_id)
            .bind(job_type)
            .bind(priority)
            .bind(idempotency_key)
            .bind(&payload_str)
            .bind(false)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                "INSERT INTO job_events (job_id, event_type, progress_pct, message, payload_json, created_at)
                 VALUES ($1, 'queued', 0, 'Job queued', '{}', $2)",
            )
            .bind(&id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            tx.commit().await.map_err(map_db_err)?;
        });

        self.get_job_for_user(&id, owner_id, false).await
    }

    pub async fn get_job_for_user(
        &self,
        job_id: &str,
        requester_id: &str,
        is_admin: bool,
    ) -> ArResult<GenerationJobRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, experience_id, job_type, priority, status, idempotency_key, input_payload_json, output_payload_json, progress_pct, error_message, cancel_requested, created_at, started_at, finished_at
                 FROM generation_jobs WHERE id = $1 AND ($3 OR owner_id = $2)",
            )
            .bind(job_id)
            .bind(requester_id)
            .bind(is_admin)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_job_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("job not found".to_string()))?;
        Ok(item)
    }

    pub async fn get_job_internal(&self, job_id: &str) -> ArResult<GenerationJobRecord> {
        let item = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, owner_id, project_id, experience_id, job_type, priority, status, idempotency_key, input_payload_json, output_payload_json, progress_pct, error_message, cancel_requested, created_at, started_at, finished_at
                 FROM generation_jobs WHERE id = $1",
            )
            .bind(job_id)
            .fetch_optional(pool)
            .await
            .map_err(map_db_err)?
            .map(|r| map_job_row!(r))
        })
        .ok_or_else(|| ArError::NotFound("job not found".to_string()))?;
        Ok(item)
    }

    pub async fn claim_next_queued_job(
        &self,
        worker_id: &str,
    ) -> ArResult<Option<GenerationJobRecord>> {
        let now = Utc::now();
        match self.pool() {
            DbPool::Postgres(pool) => {
                let mut tx = pool.begin().await.map_err(map_db_err)?;
                let row = sqlx::query(
                    "SELECT id FROM generation_jobs WHERE status = 'queued' AND cancel_requested = FALSE
                     ORDER BY priority DESC, created_at ASC LIMIT 1 FOR UPDATE SKIP LOCKED",
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_db_err)?;
                let Some(r) = row else {
                    return Ok(None);
                };
                let job_id: String = r.get("id");
                sqlx::query(
                    "UPDATE generation_jobs SET status = 'running', locked_by_worker = $1, heartbeat_at = $2, started_at = COALESCE(started_at, $2)
                     WHERE id = $3",
                )
                .bind(worker_id)
                .bind(now)
                .bind(&job_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?;
                tx.commit().await.map_err(map_db_err)?;
                Ok(Some(self.get_job_internal(&job_id).await?))
            }
            DbPool::Sqlite(pool) => {
                let mut tx = pool.begin().await.map_err(map_db_err)?;
                let row = sqlx::query(
                    "SELECT id FROM generation_jobs WHERE status = 'queued' AND cancel_requested = 0
                     ORDER BY priority DESC, created_at ASC LIMIT 1",
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_db_err)?;
                let Some(r) = row else {
                    return Ok(None);
                };
                let job_id: String = r.get("id");
                let updated = sqlx::query(
                    "UPDATE generation_jobs SET status = 'running', locked_by_worker = $1, heartbeat_at = $2, started_at = COALESCE(started_at, $2)
                     WHERE id = $3 AND status = 'queued'",
                )
                .bind(worker_id)
                .bind(now)
                .bind(&job_id)
                .execute(&mut *tx)
                .await
                .map_err(map_db_err)?
                .rows_affected();
                tx.commit().await.map_err(map_db_err)?;
                if updated == 0 {
                    return Ok(None);
                }
                Ok(Some(self.get_job_internal(&job_id).await?))
            }
        }
    }

    pub async fn update_job_progress(
        &self,
        job_id: &str,
        progress_pct: i16,
        event_type: &str,
        message: &str,
        payload: serde_json::Value,
    ) -> ArResult<JobEventRecord> {
        let now = Utc::now();
        let payload_str = payload.to_string();
        let pct = progress_pct.clamp(0, 100);
        let event_id: i64 = on_pool_exec!(self, pool => {
            sqlx::query("UPDATE generation_jobs SET progress_pct = $1, heartbeat_at = $2 WHERE id = $3")
                .bind(pct)
                .bind(now)
                .bind(job_id)
                .execute(pool)
                .await
                .map_err(map_db_err)?;

            let r = sqlx::query(
                "INSERT INTO job_events (job_id, event_type, progress_pct, message, payload_json, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
            )
            .bind(job_id)
            .bind(event_type)
            .bind(pct)
            .bind(message)
            .bind(&payload_str)
            .bind(now)
            .fetch_one(pool)
            .await
            .map_err(map_db_err)?;
            r.get::<i64, _>("id")
        });

        Ok(JobEventRecord {
            id: event_id,
            job_id: job_id.to_string(),
            event_type: event_type.to_string(),
            progress_pct: pct,
            message: message.to_string(),
            payload_json: payload,
            created_at: now,
        })
    }

    pub async fn finish_job_succeeded(
        &self,
        job_id: &str,
        output_payload: serde_json::Value,
    ) -> ArResult<JobEventRecord> {
        let now = Utc::now();
        let out_str = output_payload.to_string();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE generation_jobs SET status = 'succeeded', progress_pct = 100, output_payload_json = $1, finished_at = $2 WHERE id = $3",
            )
            .bind(&out_str)
            .bind(now)
            .bind(job_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        self.update_job_progress(job_id, 100, "succeeded", "Job completed", output_payload)
            .await
    }

    pub async fn finish_job_failed(
        &self,
        job_id: &str,
        error_message: &str,
        requeue: bool,
    ) -> ArResult<JobEventRecord> {
        let now = Utc::now();
        let next_status = if requeue { "queued" } else { "failed" };
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE generation_jobs SET status = $1, error_message = $2, locked_by_worker = NULL, finished_at = CASE WHEN $1 = 'failed' THEN $3 ELSE NULL END WHERE id = $4",
            )
            .bind(next_status)
            .bind(error_message)
            .bind(now)
            .bind(job_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        self.update_job_progress(
            job_id,
            0,
            if requeue { "retrying" } else { "failed" },
            error_message,
            serde_json::json!({ "error": error_message, "requeue": requeue }),
        )
        .await
    }

    pub async fn request_job_cancel(
        &self,
        job_id: &str,
        owner_id: &str,
    ) -> ArResult<GenerationJobRecord> {
        let cur = self.get_job_for_user(job_id, owner_id, false).await?;
        let now = Utc::now();
        let next_status = if cur.status == "queued" {
            "canceled"
        } else if cur.status == "running" {
            "canceling"
        } else {
            return Ok(cur);
        };
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE generation_jobs SET cancel_requested = $1, status = $2, finished_at = CASE WHEN $2 = 'canceled' THEN $3 ELSE finished_at END
                 WHERE id = $4 AND owner_id = $5",
            )
            .bind(true)
            .bind(next_status)
            .bind(now)
            .bind(job_id)
            .bind(owner_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        self.update_job_progress(
            job_id,
            cur.progress_pct,
            next_status,
            "Cancellation requested",
            serde_json::json!({}),
        )
        .await?;
        self.get_job_for_user(job_id, owner_id, false).await
    }

    pub async fn recover_stale_jobs(&self, stale_after_secs: i64) -> ArResult<u64> {
        let cutoff = Utc::now() - chrono::Duration::seconds(stale_after_secs);
        let affected = on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE generation_jobs SET status = 'queued', locked_by_worker = NULL
                 WHERE status = 'running' AND heartbeat_at IS NOT NULL AND heartbeat_at < $1",
            )
            .bind(cutoff)
            .execute(pool)
            .await
            .map_err(map_db_err)?
            .rows_affected()
        });
        Ok(affected)
    }

    pub async fn list_job_events(&self, job_id: &str) -> ArResult<Vec<JobEventRecord>> {
        let list = on_pool_exec!(self, pool => {
            sqlx::query(
                "SELECT id, job_id, event_type, progress_pct, message, payload_json, created_at
                 FROM job_events WHERE job_id = $1 ORDER BY id ASC",
            )
            .bind(job_id)
            .fetch_all(pool)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|r| {
                let p: String = r.get("payload_json");
                JobEventRecord {
                    id: r.get("id"),
                    job_id: r.get("job_id"),
                    event_type: r.get("event_type"),
                    progress_pct: r.get("progress_pct"),
                    message: r.get("message"),
                    payload_json: serde_json::from_str(&p).unwrap_or_else(|_| serde_json::json!({})),
                    created_at: r.get("created_at"),
                }
            })
            .collect::<Vec<_>>()
        });
        Ok(list)
    }

    pub async fn create_reconstruction_session(
        &self,
        job_id: &str,
        owner_id: &str,
        pipeline_mode: &str,
    ) -> ArResult<String> {
        let id = Uuid::now_v7().to_string();
        let now = Utc::now();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "INSERT INTO reconstruction_sessions (id, job_id, owner_id, pipeline_mode, created_at)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(&id)
            .bind(job_id)
            .bind(owner_id)
            .bind(pipeline_mode)
            .bind(now)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(id)
    }

    pub async fn update_reconstruction_session_stats(
        &self,
        session_id: &str,
        frame_count: i32,
        registered_frames: i32,
        sparse_points_count: i32,
        mean_reprojection_error: Option<f64>,
        status: &str,
        diagnostics: serde_json::Value,
    ) -> ArResult<()> {
        let diag_str = diagnostics.to_string();
        on_pool_exec!(self, pool => {
            sqlx::query(
                "UPDATE reconstruction_sessions
                 SET frame_count = $1, registered_frames = $2, sparse_points_count = $3, mean_reprojection_error = $4, status = $5, diagnostics_json = $6
                 WHERE id = $7",
            )
            .bind(frame_count)
            .bind(registered_frames)
            .bind(sparse_points_count)
            .bind(mean_reprojection_error)
            .bind(status)
            .bind(&diag_str)
            .bind(session_id)
            .execute(pool)
            .await
            .map_err(map_db_err)?;
        });
        Ok(())
    }
}
