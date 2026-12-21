//! Shared pieces: configuration, errors, random tokens.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

#[derive(Clone)]
pub struct App {
    pub db: PgPool,
    pub cfg: std::sync::Arc<Config>,
    pub http: reqwest::Client,
}

pub struct Config {
    /// Public address, e.g. `https://arkward.lol`. Login redirects and cookie security follow it.
    pub public_url: String,
    pub discord_client_id: String,
    pub discord_client_secret: String,
    /// Where raw upload files go (`ARKWARD_DATA_DIR`, default `data`).
    pub data_dir: std::path::PathBuf,
    /// The built website (`ARKWARD_WEB_DIR`, default `web/build`).
    pub web_dir: std::path::PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).map_err(|_| format!("{k} is not set"));
        Ok(Self {
            public_url: std::env::var("ARKWARD_PUBLIC_URL")
                .unwrap_or_else(|_| "https://arkward.lol".into())
                .trim_end_matches('/')
                .to_string(),
            discord_client_id: var("DISCORD_CLIENT_ID")?,
            discord_client_secret: var("DISCORD_CLIENT_SECRET")?,
            data_dir: std::env::var("ARKWARD_DATA_DIR")
                .unwrap_or_else(|_| "data".into())
                .into(),
            web_dir: std::env::var("ARKWARD_WEB_DIR")
                .unwrap_or_else(|_| "web/build".into())
                .into(),
        })
    }

    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }
}

/// An error answered as `{"error": "..."}` with a status. Internal details go to the log only.
pub struct ApiError(pub StatusCode, pub &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("database: {e}");
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// A random token with a readable prefix, e.g. `ars_…` for sessions. 256 bits.
pub fn new_token(prefix: &str) -> String {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(b))
}

/// What the database stores instead of a token.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// A short code people compare by eye: 6 characters without look-alikes (no 0/O, 1/I/L),
/// shown as `KQ7-4MZ`.
pub fn new_user_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 6];
    rand::rng().fill_bytes(&mut b);
    let c: String = b
        .iter()
        .map(|&x| ALPHABET[x as usize % ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &c[..3], &c[3..])
}

/// Normalises a code typed or pasted by a person: upper case, the dash optional.
pub fn normalise_user_code(s: &str) -> Option<String> {
    let c: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (c.len() == 6).then(|| format!("{}-{}", &c[..3], &c[3..]))
}

/// Only same-site paths may be a redirect target after login.
pub fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(n) if n.starts_with('/') && !n.starts_with("//") && !n.contains('\\') => n.into(),
        _ => "/".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_codes_are_readable_and_normalise() {
        let c = new_user_code();
        assert_eq!(c.len(), 7);
        assert_eq!(
            normalise_user_code(&c.to_lowercase().replace('-', "")),
            Some(c)
        );
        assert_eq!(normalise_user_code("kq7 4mz"), Some("KQ7-4MZ".into()));
        assert_eq!(normalise_user_code("KQ7-4M"), None);
    }

    #[test]
    fn next_must_stay_on_site() {
        assert_eq!(safe_next(Some("/pair?code=KQ7-4MZ")), "/pair?code=KQ7-4MZ");
        assert_eq!(safe_next(Some("//evil.example")), "/");
        assert_eq!(safe_next(Some("https://evil.example")), "/");
        assert_eq!(safe_next(Some("/\\evil.example")), "/");
        assert_eq!(safe_next(None), "/");
    }

    #[test]
    fn tokens_are_long_and_hash_stably() {
        let t = new_token("ars_");
        assert!(t.starts_with("ars_") && t.len() == 4 + 43);
        assert_eq!(hash_token(&t), hash_token(&t));
        assert_ne!(hash_token(&t), hash_token(&new_token("ars_")));
    }
}
