use std::path::PathBuf;

use serde::Deserialize;

use crate::error::{AppError, AppResult};

#[derive(Clone, Debug, Deserialize)]
pub struct Settings {
    pub socket: PathBuf,
    pub domains: Vec<String>,
    pub database_url: String,
}

impl Settings {
    pub fn from_env() -> AppResult<Self> {
        let raw = std::env::var("DOMAIN_MANAGER_SETTINGS").map_err(|_| {
            AppError::Internal("DOMAIN_MANAGER_SETTINGS is required, set it to the JSON settings")
        })?;
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &str) -> AppResult<Self> {
        let mut settings: Settings = serde_json::from_str(raw).map_err(|_| {
            AppError::Internal("DOMAIN_MANAGER_SETTINGS must be a JSON object")
        })?;
        settings.domains = settings
            .domains
            .iter()
            .map(|value| value.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .collect();
        Ok(settings)
    }

    pub fn domains(&self) -> &[String] {
        &self.domains
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_json_config_object() {
        let settings = Settings::from_json(
            r#"{
                "socket": "/run/custom.sock",
                "domains": ["Example.COM.", "example.org"],
                "database_url": "postgres://domain-manager@localhost/domain-manager?host=/run/postgresql"
            }"#,
        )
        .unwrap();
        assert_eq!(settings.socket, PathBuf::from("/run/custom.sock"));
        assert_eq!(
            settings.domains,
            vec!["example.com".to_string(), "example.org".to_string()]
        );
        assert_eq!(
            settings.database_url,
            "postgres://domain-manager@localhost/domain-manager?host=/run/postgresql"
        );
    }

    #[test]
    fn empty_domains_serve_no_zones() {
        let settings = Settings::from_json(
            r#"{"socket": "/run/x.sock", "database_url": "postgres://x", "domains": ["", "  "]}"#,
        )
        .unwrap();
        assert!(settings.domains.is_empty());
    }

    #[test]
    fn rejects_invalid_or_incomplete_config() {
        assert!(Settings::from_json("example.com").is_err());
        // Every field is required; missing keys crash at startup.
        assert!(Settings::from_json(r#"{"domains": []}"#).is_err());
        assert!(Settings::from_json(r#"{"socket": "/run/x.sock", "domains": []}"#).is_err());
        assert!(Settings::from_json(r#"{"database_url": "postgres://x", "domains": [1]}"#).is_err());
    }
}
