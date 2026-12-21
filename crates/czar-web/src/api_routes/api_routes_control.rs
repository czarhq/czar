use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use czar_core::models::{RunStatus, TaskStatus};
use czar_core::schedule_processor::next_scheduled_at;
use czar_core::services::commands::{self, PauseOutcome};

use crate::api::{ApiServer, StateUpdate};
use crate::api_helpers::command_error_response;
use crate::api_routes::load_visible_workflow;

pub(crate) async fn cancel_run(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(run_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Err(err) = commands::cancel_run(&*api.db, run_id).await {
        return command_error_response(err);
    }
    broadcast_run(&api, run_id, RunStatus::Cancelled);
    StatusCode::OK.into_response()
}

pub(crate) async fn pause_run(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(run_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match commands::pause_run(&*api.db, run_id).await {
        Ok(PauseOutcome::Paused) => broadcast_run(&api, run_id, RunStatus::Paused),
        Ok(PauseOutcome::AlreadyPaused) => {}
        Err(err) => return command_error_response(err),
    }
    StatusCode::OK.into_response()
}

pub(crate) async fn resume_run(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(run_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match commands::resume_run(&*api.db, run_id).await {
        Ok(status) => broadcast_run(&api, run_id, status),
        Err(err) => return command_error_response(err),
    }
    StatusCode::OK.into_response()
}

#[derive(Default, Deserialize)]
pub(crate) struct RetryRunRequest {
    /// Retry from this Task (a name or id) only.
    #[serde(default)]
    task: Option<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct RetryRunResponse {
    tasks_reset: Vec<String>,
}

pub(crate) async fn retry_run(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
    payload: Option<Json<RetryRunRequest>>,
) -> impl IntoResponse {
    let Ok(run_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let task = payload.and_then(|Json(request)| request.task);
    match commands::retry_run(&*api.db, run_id, task.as_deref()).await {
        Ok(tasks_reset) => {
            broadcast_run(&api, run_id, RunStatus::Pending);
            Json(RetryRunResponse { tasks_reset }).into_response()
        }
        Err(err) => command_error_response(err),
    }
}

pub(crate) async fn pause_task(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(task_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match commands::pause_task(&*api.db, task_id).await {
        Ok((run_id, PauseOutcome::Paused)) => {
            broadcast_task(&api, run_id, task_id, TaskStatus::Paused);
        }
        Ok((_, PauseOutcome::AlreadyPaused)) => {}
        Err(err) => return command_error_response(err),
    }
    StatusCode::OK.into_response()
}

pub(crate) async fn resume_task(
    State(api): State<ApiServer>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Ok(task_id) = Uuid::parse_str(&id) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match commands::resume_task(&*api.db, task_id).await {
        Ok(run_id) => broadcast_task(&api, run_id, task_id, TaskStatus::Pending),
        Err(err) => return command_error_response(err),
    }
    StatusCode::OK.into_response()
}

#[derive(Default, Deserialize)]
pub(crate) struct UpdateScheduleRequest {
    schedule: Option<String>,
    enabled: bool,
}

pub(crate) async fn update_workflow_schedule(
    State(api): State<ApiServer>,
    Path(name): Path<String>,
    Json(payload): Json<UpdateScheduleRequest>,
) -> impl IntoResponse {
    let workflow = match load_visible_workflow(&api, &name).await {
        Ok(wf) => wf,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };

    let now = chrono::Utc::now();
    let next_run = match payload
        .schedule
        .as_deref()
        .map(|schedule| next_scheduled_at(schedule, now))
        .transpose()
    {
        Ok(next_run) => next_run,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("Invalid cron expression: {err}"),
            )
                .into_response();
        }
    };

    if api
        .db
        .update_workflow_schedule(workflow.id, payload.schedule.as_deref(), payload.enabled)
        .await
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    // The stored next run time still belongs to the old schedule.
    let schedule_changed = payload.schedule != workflow.schedule;
    if payload.enabled
        && (schedule_changed || !workflow.schedule_enabled)
        && api
            .db
            .update_workflow_schedule_times(
                workflow.id,
                workflow.last_scheduled_at.unwrap_or(now),
                next_run,
            )
            .await
            .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    StatusCode::OK.into_response()
}

fn broadcast_run(api: &ApiServer, run_id: Uuid, status: RunStatus) {
    let _ = api.broadcast_tx.send(StateUpdate::RunUpdated {
        run_id: run_id.to_string(),
        status: status.as_str().to_string(),
    });
}

fn broadcast_task(api: &ApiServer, run_id: Uuid, task_id: Uuid, status: TaskStatus) {
    let _ = api.broadcast_tx.send(StateUpdate::TaskUpdated {
        run_id: run_id.to_string(),
        task_id: task_id.to_string(),
        status: status.as_str().to_string(),
    });
}
