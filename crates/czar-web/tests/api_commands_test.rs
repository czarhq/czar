//! The API side of the shared commands: what each request reaches, and how a
//! refused command is answered.

mod common;

use axum::http::StatusCode;
use common::TestApi;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn retry_resets_the_failed_tasks() {
    let api = TestApi::new().await;
    api.create_workflow(
        "name: broken\ntasks:\n  first:\n    executor: process\n    command: exit 1\n",
    )
    .await;
    let run = api.start_run(json!({ "workflow": "broken" })).await;
    api.schedule_until(&run, "failed").await;
    let retry = format!("{run}/retry");

    let (status, body) = api.post(&retry, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tasks_reset"], json!(["first"]));
    assert_eq!(api.get(&run).await.1["run"]["status"], "pending");

    let (status, body) = api.post(&retry, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.to_string().contains("no failed or cancelled tasks"));
}

#[tokio::test]
async fn retry_of_an_unknown_run_is_not_found() {
    let path = format!("/api/runs/{}/retry", Uuid::new_v4());
    let (status, _) = TestApi::new().await.post(&path, Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
