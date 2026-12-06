use crate::state::{ApiError, ApiResult, AppState, AuthPrincipal};
use ar_core::{GenerationJobRecord, JobEventRecord, Permission};
use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::Response;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures::stream::Stream;
use serde::Serialize;
use std::convert::Infallible;
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct JobStatusResp {
    pub job: GenerationJobRecord,
    pub events: Vec<JobEventRecord>,
}

pub async fn get_job(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<JobStatusResp>> {
    user.require_permission(Permission::JobsRead)?;
    let job = state
        .db
        .get_job_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    let events = state.db.list_job_events(&id).await.map_err(ApiError)?;
    Ok(Json(JobStatusResp { job, events }))
}

pub async fn cancel_job(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Json<GenerationJobRecord>> {
    user.require_permission(Permission::JobsCreate)?;
    let updated = state
        .jobs
        .cancel_job(&id, &user.user_id)
        .await
        .map_err(ApiError)?;
    Ok(Json(updated))
}

pub async fn stream_job_sse(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    user.require_permission(Permission::JobsRead)?;
    let _ = state
        .db
        .get_job_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;

    let past = state.db.list_job_events(&id).await.unwrap_or_default();
    let mut rx = state.jobs.subscribe();
    let job_id = id.clone();

    let stream = async_stream::stream! {
        for ev in past {
            if let Ok(json) = serde_json::to_string(&ev) {
                yield Ok(Event::default().event(&ev.event_type).data(json));
            }
        }
        loop {
            match rx.recv().await {
                Ok(ev) if ev.job_id == job_id => {
                    let terminal = matches!(ev.event_type.as_str(), "succeeded" | "failed" | "canceled");
                    if let Ok(json) = serde_json::to_string(&ev) {
                        yield Ok(Event::default().event(&ev.event_type).data(json));
                    }
                    if terminal {
                        break;
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(10))))
}

pub async fn stream_job_ws(
    State(state): State<AppState>,
    AuthPrincipal(user): AuthPrincipal,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    user.require_permission(Permission::JobsRead)?;
    let _ = state
        .db
        .get_job_for_user(&id, &user.user_id, user.is_admin())
        .await
        .map_err(ApiError)?;
    Ok(ws.on_upgrade(move |socket| handle_job_ws(socket, state, id)))
}

async fn handle_job_ws(mut socket: WebSocket, state: AppState, job_id: String) {
    let past = state.db.list_job_events(&job_id).await.unwrap_or_default();
    for ev in past {
        if let Ok(txt) = serde_json::to_string(&ev)
            && socket.send(Message::Text(txt.into())).await.is_err()
        {
            return;
        }
    }
    let mut rx = state.jobs.subscribe();
    while let Ok(ev) = rx.recv().await {
        if ev.job_id == job_id
            && let Ok(txt) = serde_json::to_string(&ev)
        {
            let terminal = matches!(ev.event_type.as_str(), "succeeded" | "failed" | "canceled");
            if socket.send(Message::Text(txt.into())).await.is_err() || terminal {
                break;
            }
        }
    }
}
