use uuid::Uuid;

use super::CommandResult;
use crate::database::Database;
use crate::models::{TaskStatus, json_inner};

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
