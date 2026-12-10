use std::{fmt, io};

use actix_web::{HttpResponse, ResponseError, http::StatusCode};
use serde::Serialize;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug)]
pub enum AppError {
    BadRequest(String),
    Unauthorized,
    Forbidden(String),
    NotFound(String),
    Conflict(String),
    Database,
    Migrate(String),
    Io(String),
    Internal(&'static str),
}

impl From<io::Error> for AppError {
    fn from(error: io::Error) -> Self {
        log::error!("I/O error: {error}");
        Self::Io(error.to_string())
    }
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        log::error!("Database error: {error}");
        Self::Database
    }
}

impl From<sqlx::migrate::MigrateError> for AppError {
    fn from(error: sqlx::migrate::MigrateError) -> Self {
        log::error!("Migration error: {error}");
        Self::Migrate(error.to_string())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(message) => write!(formatter, "{message}"),
            Self::Unauthorized => write!(formatter, "Authentication required"),
            Self::Forbidden(message) => write!(formatter, "{message}"),
            Self::NotFound(message) => write!(formatter, "{message}"),
            Self::Conflict(message) => write!(formatter, "{message}"),
            Self::Database => write!(formatter, "Database operation failed"),
            Self::Migrate(message) => write!(formatter, "Migration failed: {message}"),
            Self::Io(message) => write!(formatter, "I/O operation failed: {message}"),
            Self::Internal(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for AppError {}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl ResponseError for AppError {
    fn status_code(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Database | Self::Migrate(_) | Self::Io(_) | Self::Internal(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }

    fn error_response(&self) -> HttpResponse {
        if !matches!(self, Self::Unauthorized | Self::Forbidden(_)) {
            log::warn!("Request failed: {self}");
        }
        HttpResponse::build(self.status_code()).json(ErrorBody {
            error: self.to_string(),
        })
    }
}
