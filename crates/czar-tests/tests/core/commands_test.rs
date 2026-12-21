//! The shared Run and schedule commands (czar_core::services::commands),
//! against SQLite. The API and the CLI both call these.

use anyhow::Result;
use std::sync::Arc;

use czar_core::database::{
    NewTask, NewWorkflowTask, RunRepository, TaskRepository, WorkflowRepository,
    WorkflowSnapshotRepository,
};
use czar_core::models::{RunStatus, TaskStatus, Workflow};
use czar_core::services::commands::{self, CommandError, PauseOutcome};
use czar_store::SqliteDatabase;

#[tokio::test]
async fn cancel_records_cancelled_task_states() -> Result<()> {
    let db = setup().await?;
    let workflow = create_workflow(&db, "cancel_states").await?;
    let run = db.create_run(workflow.id, "test").await?;
    db.batch_create_dag_tasks(run.id, &[new_task(0, "a", &[]), new_task(1, "b", &["a"])])
        .await?;

    commands::cancel_run(&*db, run.id).await?;

    assert_eq!(db.get_run(run.id).await?.status(), RunStatus::Cancelled);
    let states = db.list_workflow_task_states(workflow.id).await?;
    let mut names: Vec<_> = states
        .iter()
        .filter(|state| state.last_status == TaskStatus::Cancelled)
        .map(|state| state.task_name.as_str())
        .collect();
    names.sort();
    assert_eq!(names, ["a", "b"]);
    Ok(())
}

#[tokio::test]
async fn pause_and_resume_a_run() -> Result<()> {
    let db = setup().await?;
    let workflow = create_workflow(&db, "pause_resume").await?;
    let run = db.create_run(workflow.id, "test").await?;

    assert_eq!(
        commands::pause_run(&*db, run.id).await?,
        PauseOutcome::Paused
    );
    assert_eq!(
        commands::pause_run(&*db, run.id).await?,
        PauseOutcome::AlreadyPaused
    );
    // No Tasks built yet, so it goes back to pending.
    assert_eq!(
        commands::resume_run(&*db, run.id).await?,
        RunStatus::Pending
    );
    assert!(matches!(
        commands::resume_run(&*db, run.id).await,
        Err(CommandError::Conflict(_))
    ));

    db.update_run_status(run.id, RunStatus::Success, None)
        .await?;
    assert!(matches!(
        commands::pause_run(&*db, run.id).await,
        Err(CommandError::Conflict(_))
    ));
    Ok(())
}

#[tokio::test]
async fn retry_resets_failed_tasks_and_what_they_skipped() -> Result<()> {
    let db = setup().await?;
    let workflow = create_workflow(&db, "retry").await?;
    let run = db.create_run(workflow.id, "test").await?;
    db.batch_create_dag_tasks(
        run.id,
        &[
            new_task(0, "extract", &[]),
            new_task(1, "load", &["extract"]),
            new_task(2, "report", &["load"]),
            new_task(3, "other", &[]),
        ],
    )
    .await?;
    let tasks = db.list_tasks(run.id).await?;
    let id = |name: &str| tasks.iter().find(|t| t.task_name == name).unwrap().id;
    db.update_task_status(id("extract"), TaskStatus::Success, None, None)
        .await?;
    db.update_task_status(id("load"), TaskStatus::Failed, None, Some("boom"))
        .await?;
    db.update_task_status(id("report"), TaskStatus::Skipped, None, None)
        .await?;
    db.update_task_status(id("other"), TaskStatus::Success, None, None)
        .await?;
    db.update_run_status(run.id, RunStatus::Failed, None)
        .await?;

    let reset = commands::retry_run(&*db, run.id, None).await?;

    assert_eq!(reset, ["load", "report"]);
    assert_eq!(db.get_run(run.id).await?.status(), RunStatus::Pending);
    let tasks = db.list_tasks(run.id).await?;
    let status = |name: &str| tasks.iter().find(|t| t.task_name == name).unwrap().status();
    assert_eq!(status("extract"), TaskStatus::Success);
    assert_eq!(status("load"), TaskStatus::Pending);
    assert_eq!(status("report"), TaskStatus::Pending);
    assert_eq!(status("other"), TaskStatus::Success);

    // Nothing failed any more, and a task that didn't fail isn't a root.
    assert!(matches!(
        commands::retry_run(&*db, run.id, None).await,
        Err(CommandError::Conflict(_))
    ));
    assert!(matches!(
        commands::retry_run(&*db, run.id, Some("extract")).await,
        Err(CommandError::Conflict(_))
    ));
    assert!(matches!(
        commands::retry_run(&*db, run.id, Some("missing")).await,
        Err(CommandError::Invalid(_))
    ));
    Ok(())
}

async fn setup() -> Result<Arc<SqliteDatabase>> {
    let db = Arc::new(SqliteDatabase::new(":memory:").await?);
    db.run_migrations().await?;
    Ok(db)
}

/// A Workflow `first` → `second`, applied with its YAML.
async fn create_workflow(db: &SqliteDatabase, name: &str) -> Result<Workflow> {
    let workflow = db
        .create_workflow(name, None, "dag", "local", "local", "dag", None, None)
        .await?;
    let tasks = vec![
        NewWorkflowTask {
            task_index: 0,
            task_name: "first".to_string(),
            executor_type: "process".to_string(),
            depends_on: vec![],
            params: serde_json::json!({"command": "echo first"}),
            signature: None,
        },
        NewWorkflowTask {
            task_index: 1,
            task_name: "second".to_string(),
            executor_type: "process".to_string(),
            depends_on: vec!["first".to_string()],
            params: serde_json::json!({"command": "echo second"}),
            signature: None,
        },
    ];
    db.create_workflow_tasks(workflow.id, &tasks).await?;
    let source_yaml = format!(
        "name: {name}\ntasks:\n  first:\n    executor: process\n    command: echo first\n  second:\n    executor: process\n    command: echo second\n    depends_on: [first]\n"
    );
    let snapshot = db
        .create_or_get_snapshot(
            workflow.id,
            &format!("snapshot-{name}"),
            serde_json::to_value(&tasks)?,
            Some(source_yaml),
        )
        .await?;
    db.update_workflow_snapshot(workflow.id, snapshot.id)
        .await?;
    db.get_workflow(name).await
}

fn new_task(index: i32, name: &str, depends_on: &[&str]) -> NewTask {
    NewTask {
        task_index: index,
        task_name: name.to_string(),
        executor_type: "process".to_string(),
        depends_on: depends_on.iter().map(|dep| dep.to_string()).collect(),
        params: serde_json::json!({"command": "echo ok"}),
        max_retries: 0,
        timeout_seconds: Some(1),
    }
}
