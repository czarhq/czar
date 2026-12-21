//! The commands that change Runs, Tasks and schedules, shared by the API and the CLI.

use thiserror::Error;

use crate::database::is_not_found;

mod control;

pub use control::{
    PauseOutcome, cancel_run, pause_run, pause_task, resume_run, resume_task, retry_run,
};

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    /// A valid request, but not in the current state, such as pausing a finished Run.
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Store(anyhow::Error),
}

pub type CommandResult<T> = Result<T, CommandError>;

impl From<anyhow::Error> for CommandError {
    fn from(err: anyhow::Error) -> Self {
        if is_not_found(&err) {
            Self::NotFound(err.to_string())
        } else {
            Self::Store(err)
        }
    }
}
