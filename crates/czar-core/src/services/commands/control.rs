use uuid::Uuid;

use super::{CommandError, CommandResult};
use crate::database::Database;
use crate::models::{RunStatus, Task, TaskStatus, json_inner};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseOutcome {
    Paused,
    AlreadyPaused,
}

/// Cancels the Run, and saves "cancelled" as the latest status of its Tasks,
/// which the Workflow keeps for later Runs of only some Tasks. If saving that
/// fails, the Run is still cancelled.
pub async fn cancel_run(db: &dyn Database, run_id: Uuid) -> CommandResult<()> {
    let run = db.get_run(run_id).await?;
    db.cancel_run(run_id).await?;
    for task in db.list_tasks(run_id).await? {
        if !matches!(task.status(), TaskStatus::Cancelled) {
            continue;
        }
        if let Err(err) = db
            .upsert_workflow_task_state(
                run.workflow_id,
                &task.task_name,
                TaskStatus::Cancelled,
                run_id,
                task.id,
                task.output.as_ref().map(|value| json_inner(value).clone()),
                task.error.as_deref(),
                task.finished_at,
            )
            .await
        {
            tracing::warn!(%run_id, task = %task.task_name, "failed to record the cancelled task state: {err:#}");
        }
    }
    Ok(())
}

/// Tasks already dispatched keep running.
pub async fn pause_run(db: &dyn Database, run_id: Uuid) -> CommandResult<PauseOutcome> {
    let run = db.get_run(run_id).await?;
    match run.status() {
        RunStatus::Success | RunStatus::Failed | RunStatus::Cancelled => {
            return Err(CommandError::Conflict(format!(
                "run {run_id} is {}, so it can't be paused",
                run.status_str()
            )));
        }
        RunStatus::Paused => return Ok(PauseOutcome::AlreadyPaused),
        RunStatus::Pending | RunStatus::Running => {}
    }
    db.update_run_status(run_id, RunStatus::Paused, None)
        .await?;
    Ok(PauseOutcome::Paused)
}

/// Back to `pending` if the Scheduler hasn't built the Run's Tasks yet, else `running`.
pub async fn resume_run(db: &dyn Database, run_id: Uuid) -> CommandResult<RunStatus> {
    let run = db.get_run(run_id).await?;
    if run.status() != RunStatus::Paused {
        return Err(CommandError::Conflict(format!(
            "run {run_id} is {}, not paused",
            run.status_str()
        )));
    }
    let new_status = if db.list_tasks(run_id).await?.is_empty() {
        RunStatus::Pending
    } else {
        RunStatus::Running
    };
    db.update_run_status(run_id, new_status, None).await?;
    Ok(new_status)
}

/// Returns the Task's Run too, for the caller's broadcast.
pub async fn pause_task(db: &dyn Database, task_id: Uuid) -> CommandResult<(Uuid, PauseOutcome)> {
    let task = find_task(db, task_id).await?;
    match task.status() {
        TaskStatus::Pending => {}
        TaskStatus::Paused => return Ok((task.run_id, PauseOutcome::AlreadyPaused)),
        _ => {
            return Err(CommandError::Conflict(format!(
                "task '{}' is {}; only a pending task can be paused",
                task.task_name,
                task.status_str()
            )));
        }
    }
    db.update_task_status(task_id, TaskStatus::Paused, None, None)
        .await?;
    Ok((task.run_id, PauseOutcome::Paused))
}

pub async fn resume_task(db: &dyn Database, task_id: Uuid) -> CommandResult<Uuid> {
    let task = find_task(db, task_id).await?;
    if task.status() != TaskStatus::Paused {
        return Err(CommandError::Conflict(format!(
            "task '{}' is {}, not paused",
            task.task_name,
            task.status_str()
        )));
    }
    db.update_task_status(task_id, TaskStatus::Pending, None, None)
        .await?;
    Ok(task.run_id)
}

async fn find_task(db: &dyn Database, task_id: Uuid) -> CommandResult<Task> {
    let (run_id, _) = db.get_task_identity(task_id).await?;
    db.list_tasks(run_id)
        .await?
        .into_iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| CommandError::NotFound(format!("task not found: {task_id}")))
}
