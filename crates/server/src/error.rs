//! Error type for the server, with an HTTP `IntoResponse` implementation.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

/// A serializable body returned for every error response.
#[derive(Debug, Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

/// Everything that can go wrong while serving requests.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// SQLx failed (connection loss, constraint violation, bad query, ...).
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    /// The process was configured in an invalid way.
    #[error("configuration error: {0}")]
    Config(String),

    /// A JSON payload could not be decoded or encoded.
    #[error("invalid JSON: {0}")]
    Json(String),

    /// A filesystem operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Applying SQL migrations failed.
    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    /// A WebSocket handshake or frame failed.
    #[error("websocket error: {0}")]
    WebSocket(String),

    /// The requested resource does not exist.
    #[error("resource not found")]
    NotFound,

    /// The request is not authenticated.
    #[error("authentication required")]
    Unauthorized,

    /// The authenticated user lacks the permission required by the request.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// The request body failed validation.
    #[error("bad request: {0}")]
    BadRequest(String),

    /// The resource already exists (for example a duplicate email or channel).
    #[error("conflict: {0}")]
    Conflict(String),

    /// An unexpected failure that should not be disclosed to the client.
    #[error("internal server error")]
    Internal,
}

impl AppError {
    /// The HTTP status that best represents this error.
    pub fn status_code(&self) -> StatusCode {
        match self {
            AppError::Database(_)
            | AppError::Config(_)
            | AppError::Io(_)
            | AppError::Migration(_)
            | AppError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            AppError::Json(_) => StatusCode::BAD_REQUEST,
            AppError::WebSocket(_) => StatusCode::BAD_GATEWAY,
            AppError::NotFound => StatusCode::NOT_FOUND,
            AppError::Unauthorized => StatusCode::UNAUTHORIZED,
            AppError::Forbidden(_) => StatusCode::FORBIDDEN,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Conflict(_) => StatusCode::CONFLICT,
        }
    }

    /// A stable machine-readable code for this error.
    pub fn code(&self) -> &'static str {
        match self {
            AppError::Database(_) => "database_error",
            AppError::Config(_) => "configuration_error",
            AppError::Json(_) => "invalid_json",
            AppError::Io(_) => "io_error",
            AppError::Migration(_) => "migration_error",
            AppError::WebSocket(_) => "websocket_error",
            AppError::NotFound => "not_found",
            AppError::Unauthorized => "unauthorized",
            AppError::Forbidden(_) => "forbidden",
            AppError::BadRequest(_) => "bad_request",
            AppError::Conflict(_) => "conflict",
            AppError::Internal => "internal_error",
        }
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        AppError::Json(err.to_string())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status_code();
        let body = ErrorBody {
            code: self.code(),
            message: self.to_string(),
        };

        (status, Json(body)).into_response()
    }
}

/// Convenience alias for fallible server code.
pub type AppResult<T> = Result<T, AppError>;

/// Whether a database error is a UNIQUE constraint violation.
///
/// SQLite reports this as extended code 2067 (`SQLITE_CONSTRAINT_UNIQUE`); the
/// message check covers builds that report a different code.
pub fn is_unique_violation(err: &AppError) -> bool {
    match err {
        AppError::Database(sqlx::Error::Database(db_err)) => {
            db_err.code().as_deref() == Some("2067")
                || db_err
                    .message()
                    .to_lowercase()
                    .contains("unique constraint")
        }
        _ => false,
    }
}
