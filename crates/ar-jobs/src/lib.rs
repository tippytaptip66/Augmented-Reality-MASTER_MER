use ar_core::{ArError, ArResult, GenerationJobRecord, JobEventRecord, PlatformConfig};
use ar_database::Database;
use dashmap::DashMap;
use redis::AsyncCommands;
use std::sync::Arc;
use tokio::sync::{Semaphore, broadcast};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct JobBroker {
    db: Database,
    events_tx: broadcast::Sender<JobEventRecord>,
    cancellations: Arc<DashMap<String, CancellationToken>>,
    queue_permits: Arc<Semaphore>,
    redis_url: Option<String>,
}

impl JobBroker {
    pub fn new(db: Database, cfg: &PlatformConfig) -> Self {
        let (events_tx, _) = broadcast::channel(1024);
        let redis_url = if cfg.use_inprocess_broker {
            None
        } else {
            Some(cfg.redis_url.clone())
        };
        Self {
            db,
            events_tx,
            cancellations: Arc::new(DashMap::new()),
            queue_permits: Arc::new(Semaphore::new(cfg.max_queue_depth.max(16))),
            redis_url,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<JobEventRecord> {
        self.events_tx.subscribe()
    }

    pub async fn enqueue_job(
        &self,
        owner_id: &str,
        project_id: Option<&str>,
        experience_id: Option<&str>,
        job_type: &str,
        priority: i16,
        idempotency_key: Option<&str>,
        input_payload: serde_json::Value,
    ) -> ArResult<GenerationJobRecord> {
        let _permit = self
            .queue_permits
            .try_acquire()
            .map_err(|_| ArError::RateLimited)?;

        let job = self
            .db
            .enqueue_generation_job(
                owner_id,
                project_id,
                experience_id,
                job_type,
                priority,
                idempotency_key,
                input_payload,
            )
            .await?;

        self.cancellations
            .insert(job.id.clone(), CancellationToken::new());

        // Notify optional Redis queue/pubsub if configured
        if let Some(url) = &self.redis_url
            && let Ok(client) = redis::Client::open(url.as_str())
            && let Ok(mut conn) = client.get_multiplexed_async_connection().await
        {
            let score = (100 - priority as i64) * 1_000_000_000 + chrono::Utc::now().timestamp();
            let _: Result<(), _> = conn.zadd("ar:jobs:priority", &job.id, score).await;
            let _: Result<(), _> = conn.publish("ar:jobs:wake", &job.id).await;
        }

        let _ = self.events_tx.send(JobEventRecord {
            id: 0,
            job_id: job.id.clone(),
            event_type: "queued".to_string(),
            progress_pct: 0,
            message: "Job queued".to_string(),
            payload_json: serde_json::json!({ "job_type": job.job_type }),
            created_at: chrono::Utc::now(),
        });

        Ok(job)
    }

    pub async fn cancel_job(&self, job_id: &str, owner_id: &str) -> ArResult<GenerationJobRecord> {
        let updated = self.db.request_job_cancel(job_id, owner_id).await?;
        if let Some(tok) = self.cancellations.get(job_id) {
            tok.cancel();
        }
        let _ = self.events_tx.send(JobEventRecord {
            id: 0,
            job_id: job_id.to_string(),
            event_type: updated.status.clone(),
            progress_pct: updated.progress_pct,
            message: "Cancellation requested".to_string(),
            payload_json: serde_json::json!({}),
            created_at: chrono::Utc::now(),
        });
        Ok(updated)
    }

    pub fn token_for(&self, job_id: &str) -> CancellationToken {
        self.cancellations
            .entry(job_id.to_string())
            .or_insert_with(CancellationToken::new)
            .clone()
    }

    pub async fn report_progress(
        &self,
        job_id: &str,
        progress_pct: i16,
        message: &str,
        payload: serde_json::Value,
    ) -> ArResult<()> {
        let ev = self
            .db
            .update_job_progress(job_id, progress_pct, "progress", message, payload)
            .await?;
        let _ = self.events_tx.send(ev);
        Ok(())
    }

    pub async fn complete_success(
        &self,
        job_id: &str,
        output_payload: serde_json::Value,
    ) -> ArResult<()> {
        let ev = self.db.finish_job_succeeded(job_id, output_payload).await?;
        let _ = self.events_tx.send(ev);
        self.cancellations.remove(job_id);
        Ok(())
    }

    pub async fn complete_failure(
        &self,
        job_id: &str,
        error_message: &str,
        requeue: bool,
    ) -> ArResult<()> {
        let ev = self
            .db
            .finish_job_failed(job_id, error_message, requeue)
            .await?;
        let _ = self.events_tx.send(ev);
        if !requeue {
            self.cancellations.remove(job_id);
        }
        Ok(())
    }
}
