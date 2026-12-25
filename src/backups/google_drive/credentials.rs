use std::fmt;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use chrono::{Duration, Utc};
use serde::{Serialize, Deserialize};
use uuid::Uuid;
use zeroize::Zeroize;
use crate::{AppError, exe_directory};
use crate::backups::google_drive::token::Token;
use crate::secure::Secure;

#[derive(Serialize, Deserialize)]
pub struct Credentials {
    client_id: String,
    client_secret: String,
    token: Option<Secure<Token>>
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("token", &self.token)
            .finish()
    }
}

impl Drop for Credentials {
    fn drop(&mut self) {
        self.client_secret.zeroize();
    }
}

impl Credentials {
    pub fn load() -> Result<Self, AppError> {
        let path = Self::path()?;
        let file = File::open(path)?;
        Ok(serde_json::from_reader(file)?)
    }

    pub fn update(&mut self, token: Token) -> Result<(), AppError> {
        self.token = Some(Secure::new(token));
        self.save()
    }

    pub fn update_access_token(
        &mut self,
        access_token: String,
        expires_in: i64,
        refresh_token: Option<String>,
    ) -> Result<(), AppError> {
        let token = self.token
            .as_mut()
            .ok_or(AppError::internal("Token is empty"))?
            .value_mut();

        let now = Utc::now();

        token.access_token.zeroize();
        token.access_token = access_token;
        token.access_token_expired_at = now + Duration::seconds(expires_in);
        if let Some(refresh_token) = refresh_token.filter(|t| !t.is_empty()) {
            token.refresh_token.zeroize();
            token.refresh_token = refresh_token;
        }

        self.save()
    }

    fn save(&self) -> Result<(), AppError> {
        let path = Self::path()?;
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> Result<(), AppError> {
        let temp_path = path.with_file_name(format!(".credentials-{}.tmp", Uuid::new_v4()));
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temp_path)?;
        let written = serde_json::to_writer_pretty(&file, self)
            .map_err(AppError::from)
            .and_then(|()| {
                file.sync_all()?;
                Ok(())
            });
        drop(file);

        let result = written.and_then(|()| {
            fs::rename(&temp_path, path)?;
            Ok(())
        });
        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }

    fn path() -> Result<PathBuf, AppError> {
        Ok(exe_directory()?.join("credentials.json"))
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn client_secret(&self) -> &str {
        &self.client_secret
    }

    pub fn access_token(&self) -> &str {
        if let Some(token) = &self.token {
            &token.value().access_token
        } else {
            ""
        }
    }

    pub fn refresh_token(&self) -> &str {
        if let Some(token) = &self.token {
            &token.value().refresh_token
        } else {
            ""
        }
    }

    pub fn is_token_empty(&self) -> bool {
        self.token.is_none()
    }

    pub fn is_token_expired(&self) -> bool {
        if let Some(token) = &self.token {
            let now = Utc::now();
            token.value().access_token_expired_at <= now + Duration::seconds(60)
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("notepad-creds-test-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn debug_redacts_credentials_secrets() {
        let creds = Credentials {
            client_id: "public-client-id".to_string(),
            client_secret: "top-secret-client-secret".to_string(),
            token: Some(Secure::new(Token {
                access_token: "ya29.secret-access".to_string(),
                access_token_expired_at: Utc::now(),
                refresh_token: "1//secret-refresh".to_string(),
            })),
        };
        let debug = format!("{creds:?}");
        assert!(debug.contains("public-client-id"));
        assert!(!debug.contains("top-secret-client-secret"));
        assert!(!debug.contains("ya29.secret-access"));
        assert!(!debug.contains("1//secret-refresh"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn save_to_writes_atomically_and_cleans_up_temp_on_failure() {
        let dir = TestDir::new();
        let path = dir.0.join("credentials.json");
        let creds = Credentials {
            client_id: "client-1".to_string(),
            client_secret: "secret-1".to_string(),
            token: Some(Secure::new(Token {
                access_token: "access-1".to_string(),
                access_token_expired_at: Utc::now(),
                refresh_token: "refresh-1".to_string(),
            })),
        };

        creds.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let loaded: Credentials = serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(loaded.client_id(), "client-1");
        assert_eq!(loaded.client_secret(), "secret-1");
        assert_eq!(loaded.access_token(), "access-1");
        assert_eq!(loaded.refresh_token(), "refresh-1");

        // Replacing an existing file leaves no temporary files behind.
        let updated = Credentials {
            client_id: "client-2".to_string(),
            client_secret: "secret-2".to_string(),
            token: None,
        };
        updated.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let reloaded: Credentials = serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(reloaded.client_id(), "client-2");
        assert!(reloaded.is_token_empty());

        // When rename fails (destination is a directory), the temp file is removed.
        let dir_target = dir.0.join("dir-target");
        fs::create_dir(&dir_target).unwrap();
        assert!(updated.save_to(&dir_target).is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }
}