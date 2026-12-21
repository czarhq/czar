use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use czar_core::config::OrchestratorConfig;
use czar_core::scheduler::Scheduler;
use czar_executors::ExecutorManager;
use czar_store::SqliteDatabase;
use czar_web::api::{ApiServer, build_router};

/// The API over an in-memory database, used only through requests.
pub struct TestApi {
    app: axum::Router,
    db: Arc<SqliteDatabase>,
}

impl TestApi {
    pub async fn new() -> Self {
        let db = Arc::new(SqliteDatabase::new(":memory:").await.expect("db"));
        db.run_migrations().await.expect("migrations");
        let app = build_router(ApiServer::new(db.clone()));
        Self { app, db }
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, Value::Null).await
    }

    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(Method::POST, path, body).await
    }

    pub async fn create_workflow(&self, yaml: &str) {
        let (status, body) = self.post("/api/workflows", json!({ "yaml": yaml })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Starts a Run and returns its path, `/api/runs/{id}`.
    pub async fn start_run(&self, request: Value) -> String {
        let (status, body) = self.post("/api/runs", request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        format!("/api/runs/{}", body["run_id"].as_str().expect("run id"))
    }

    /// Runs the Scheduler until the Run has this status.
    pub async fn schedule_until(&self, run: &str, status: &str) {
        let config = OrchestratorConfig::fast_test();
        let executors = Arc::new(ExecutorManager::new());
        let scheduler = Scheduler::new_with_config(self.db.clone(), executors, config);
        let reached = async {
            while self.get(run).await.1["run"]["status"] != status {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            _ = scheduler.run() => panic!("the scheduler stopped"),
            result = tokio::time::timeout(Duration::from_secs(10), reached) => {
                result.unwrap_or_else(|_| panic!("the run never became {status}"));
            }
        }
    }

    /// `Value::Null` sends no body. An answer that isn't JSON comes back as a string.
    async fn send(&self, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(path);
        let request = match body {
            Value::Null => request.body(Body::empty()),
            body => request
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
        };
        let response = self.app.clone().oneshot(request.unwrap()).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, body)
    }
}
