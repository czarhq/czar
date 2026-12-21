use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
pub use czar_core::database::is_not_found;
use czar_core::services::commands::CommandError;

pub fn fmt_time(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339()
}

pub(crate) fn command_error_response(err: CommandError) -> Response {
    match err {
        CommandError::NotFound(msg) => (StatusCode::NOT_FOUND, msg).into_response(),
        CommandError::Invalid(msg) => (StatusCode::BAD_REQUEST, msg).into_response(),
        CommandError::Conflict(msg) => (StatusCode::CONFLICT, msg).into_response(),
        CommandError::Store(err) => {
            tracing::error!("command failed: {err:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
