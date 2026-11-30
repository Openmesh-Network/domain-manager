use std::path::PathBuf;

use crate::error::{AppError, AppResult};

#[derive(Clone, Debug)]
pub struct Config {
    pub socket: PathBuf,
    pub domain: Option<String>,
    pub database_url: String,
}

impl Config {
    pub fn from_env() -> AppResult<Self> {
        let socket = std::env::var("SOCKET")
            .unwrap_or_else(|_| "/run/subdomain-distributor/subdomain-distributor.sock".to_string())
            .into();

        let domain = std::env::var("DOMAIN")
            .ok()
            .map(|value| value.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|value| !value.is_empty());

        let database_url = std::env::var("DATABASE_URL").map_err(|_| {
            AppError::Internal("DATABASE_URL is required, set it to the PostgreSQL DSN")
        })?;

        Ok(Self {
            socket,
            domain,
            database_url,
        })
    }

    pub fn domain(&self) -> AppResult<&str> {
        self.domain
            .as_deref()
            .ok_or(AppError::Internal("DOMAIN is required for this command"))
    }
}
