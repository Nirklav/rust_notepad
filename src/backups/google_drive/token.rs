use std::fmt;
use chrono::{DateTime, Duration, Utc};
use serde::{Serialize, Deserialize};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    pub access_token_expired_at: DateTime<Utc>,
    pub refresh_token: String,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("access_token", &"[REDACTED]")
            .field("access_token_expired_at", &self.access_token_expired_at)
            .field("refresh_token", &"[REDACTED]")
            .finish()
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
pub struct RawToken {
    pub token_type: Option<String>,
    pub access_token: Option<String>,
    pub expires_in: i64,
    pub refresh_token: Option<String>,
    #[serde(default, alias = "x_refresh_token_expires_in")]
    pub refresh_token_expires_in: i64,
    pub scope: Option<String>,
}

impl fmt::Debug for RawToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawToken")
            .field("token_type", &self.token_type)
            .field("access_token", &self.access_token.as_ref().map(|_| "[REDACTED]"))
            .field("expires_in", &self.expires_in)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "[REDACTED]"))
            .field("refresh_token_expires_in", &self.refresh_token_expires_in)
            .field("scope", &self.scope)
            .finish()
    }
}

impl Drop for RawToken {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

impl RawToken {
    pub fn token(mut self) -> Option<Token> {
        if let Some(access_token) = self.access_token.take() {
            if let Some(refresh_token) = self.refresh_token.take() {
                let now = Utc::now();

                return Some(Token {
                    access_token,
                    refresh_token,
                    access_token_expired_at: now + Duration::seconds(self.expires_in)
                })
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_token_secrets() {
        let token = Token {
            access_token: "ya29.super-secret-access".to_string(),
            access_token_expired_at: Utc::now(),
            refresh_token: "1//super-secret-refresh".to_string(),
        };
        let debug = format!("{token:?}");
        assert!(!debug.contains("ya29.super-secret-access"));
        assert!(!debug.contains("1//super-secret-refresh"));
        assert!(debug.contains("[REDACTED]"));

        let raw = RawToken {
            token_type: Some("Bearer".to_string()),
            access_token: Some("ya29.raw-access".to_string()),
            expires_in: 3600,
            refresh_token: Some("1//raw-refresh".to_string()),
            refresh_token_expires_in: 86400,
            scope: Some("drive.file".to_string()),
        };
        let raw_debug = format!("{raw:?}");
        assert!(!raw_debug.contains("ya29.raw-access"));
        assert!(!raw_debug.contains("1//raw-refresh"));
        assert!(raw_debug.contains("[REDACTED]"));
        assert!(raw_debug.contains("Bearer"));
    }
}