//! Identity supplied by xnode-auth through the reverse proxy.

use std::future::{Ready, ready};

use actix_web::{FromRequest, HttpRequest, dev::Payload};

use crate::error::{AppError, AppResult};

#[derive(Debug)]
pub struct AuthenticatedUser(String);

impl AuthenticatedUser {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromRequest for AuthenticatedUser {
    type Error = AppError;
    type Future = Ready<AppResult<Self>>;

    fn from_request(request: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        ready(
            request
                .headers()
                .get("xnode-auth-user")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| Self(value.to_string()))
                .ok_or(AppError::Unauthorized),
        )
    }
}

pub fn require_owner(user: &str, owner: &str) -> AppResult<()> {
    if user == owner {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "Only the owner may perform this action".into(),
        ))
    }
}
