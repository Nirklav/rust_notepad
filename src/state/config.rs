use std::fs::{self, File};
use std::path::{Path, PathBuf};
use serde::{Serialize, Deserialize};
use uuid::Uuid;
use crate::{AppError, exe_directory};

fn default_word_wrap() -> bool {
    true
}

fn default_font_size() -> f32 {
    14.0
}

fn default_width() -> f32 {
    1000.0
}

fn default_height() -> f32 {
    660.0
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Config {
    pub auto_backup: bool,
    pub backup_folder: String,
    pub backup_file: String,
    #[serde(default)]
    pub dark_mode: Option<bool>,
    #[serde(default = "default_word_wrap")]
    pub word_wrap: bool,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_width")]
    pub width: f32,
    #[serde(default = "default_height")]
    pub height: f32
}

impl Config {
    pub fn load() -> Result<Self, AppError> {
        let config_path = Config::config_path()?;
        if config_path.exists() {
            let file = File::open(config_path)?;
            Ok(serde_json::from_reader(file)?)
        } else {
            let empty = Config {
                auto_backup: false,
                backup_folder: "Backups".to_string(),
                backup_file: "notepad_backup.zip".to_string(),
                dark_mode: None,
                word_wrap: default_word_wrap(),
                font_size: default_font_size(),
                width: default_width(),
                height: default_height()
            };
            empty.save_to(&config_path)?;
            Ok(empty)
        }
    }

    pub fn save(&self) -> Result<(), AppError> {
        let config_path = Config::config_path()?;
        self.save_to(&config_path)
    }

    fn save_to(&self, path: &Path) -> Result<(), AppError> {
        let temp_path = path.with_file_name(format!(".config-{}.tmp", Uuid::new_v4()));
        let file = File::options().write(true).create_new(true).open(&temp_path)?;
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

    fn config_path() -> Result<PathBuf, AppError> {
        Ok(exe_directory()?.join("config.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("notepad-config-test-{}", Uuid::new_v4()));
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
    fn save_to_writes_atomically_and_cleans_up_temp_on_failure() {
        let dir = TestDir::new();
        let path = dir.0.join("config.json");
        let first = Config {
            auto_backup: false,
            backup_folder: "Backups".to_string(),
            backup_file: "notepad_backup.zip".to_string(),
            dark_mode: None,
            word_wrap: true,
            font_size: 14.0,
            width: 1000.0,
            height: 660.0
        };

        first.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let loaded: Config = serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(loaded, first);

        let second = Config {
            auto_backup: true,
            backup_folder: "MyBackups".to_string(),
            backup_file: "notes.zip".to_string(),
            dark_mode: Some(true),
            word_wrap: false,
            font_size: 16.0,
            width: 1000.0,
            height: 660.0
        };
        second.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        let reloaded: Config = serde_json::from_reader(File::open(&path).unwrap()).unwrap();
        assert_eq!(reloaded, second);

        let dir_target = dir.0.join("dir-target");
        fs::create_dir(&dir_target).unwrap();
        assert!(second.save_to(&dir_target).is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    fn deserializes_legacy_config_with_default_ui_preferences() {
        let legacy_json = r#"{
            "auto_backup": true,
            "backup_folder": "Backups",
            "backup_file": "notepad_backup.zip"
        }"#;
        let config: Config = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            config,
            Config {
                auto_backup: true,
                backup_folder: "Backups".to_string(),
                backup_file: "notepad_backup.zip".to_string(),
                dark_mode: None,
                word_wrap: true,
                font_size: 14.0,
                width: 1000.0,
                height: 660.0   
            }
        );
    }
}