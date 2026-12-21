use std::collections::{HashMap, HashSet, VecDeque};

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

/// Resets the failed and cancelled Tasks (or only `task`, a name or id) and the
/// unfinished ones downstream of them. Returns the names of the Tasks reset.
pub async fn retry_run(
    db: &dyn Database,
    run_id: Uuid,
    task: Option<&str>,
) -> CommandResult<Vec<String>> {
    db.get_run(run_id).await?;
    let tasks = db.list_tasks(run_id).await?;
    if tasks.is_empty() {
        return Err(CommandError::Conflict(format!(
            "run {run_id} has no tasks yet"
        )));
    }
    let roots = retry_roots(&tasks, run_id, task)?;
    let task_by_name: HashMap<&str, &Task> = tasks
        .iter()
        .map(|task| (task.task_name.as_str(), task))
        .collect();

    let reverse_deps = reverse_dependencies(&tasks);
    let mut reset: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = roots.into_iter().collect();
    while let Some(name) = queue.pop_front() {
        if !reset.insert(name.clone()) {
            continue;
        }
        for child in reverse_deps.get(&name).into_iter().flatten() {
            if let Some(task) = task_by_name.get(child.as_str())
                && matches!(
                    task.status(),
                    TaskStatus::Failed | TaskStatus::Skipped | TaskStatus::Cancelled
                )
            {
                queue.push_back(child.clone());
            }
        }
    }

    let mut reset_names: Vec<String> = reset.into_iter().collect();
    reset_names.sort();
    for name in &reset_names {
        let task = task_by_name[name.as_str()];
        db.reset_task_for_retry(task.id, Some("manual retry"), None)
            .await?;
    }
    db.update_run_status(run_id, RunStatus::Pending, None)
        .await?;
    Ok(reset_names)
}

async fn find_task(db: &dyn Database, task_id: Uuid) -> CommandResult<Task> {
    let (run_id, _) = db.get_task_identity(task_id).await?;
    db.list_tasks(run_id)
        .await?
        .into_iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| CommandError::NotFound(format!("task not found: {task_id}")))
}

fn retry_roots(tasks: &[Task], run_id: Uuid, task: Option<&str>) -> CommandResult<Vec<String>> {
    let retryable =
        |task: &Task| matches!(task.status(), TaskStatus::Failed | TaskStatus::Cancelled);
    if let Some(selector) = task {
        let task = tasks
            .iter()
            .find(|task| task.task_name == selector || task.id.to_string() == selector)
            .ok_or_else(|| {
                CommandError::Invalid(format!(
                    "no task named or identified by '{selector}' in run {run_id}"
                ))
            })?;
        if !retryable(task) {
            return Err(CommandError::Conflict(format!(
                "task '{}' is {}, so retry expects a failed or cancelled task root",
                task.task_name,
                task.status_str()
            )));
        }
        return Ok(vec![task.task_name.clone()]);
    }
    let names: Vec<String> = tasks
        .iter()
        .filter(|task| retryable(task))
        .map(|task| task.task_name.clone())
        .collect();
    if names.is_empty() {
        return Err(CommandError::Conflict(format!(
            "run {run_id} has no failed or cancelled tasks to retry"
        )));
    }
    Ok(names)
}

fn reverse_dependencies(tasks: &[Task]) -> HashMap<String, Vec<String>> {
    let mut reverse: HashMap<String, Vec<String>> = HashMap::new();
    for task in tasks {
        for dep in &task.depends_on {
            reverse
                .entry(dep.clone())
                .or_default()
                .push(task.task_name.clone());
        }
    }
    reverse
}
