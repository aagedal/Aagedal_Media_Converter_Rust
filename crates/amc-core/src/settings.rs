use crate::preset::{ExportPreset, PresetOptions};
use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub output_dir: PathBuf,
    pub default_preset: ExportPreset,
    pub preset_options: PresetOptions,
    pub overwrite_existing: bool,
    #[serde(default)]
    pub watch_folder_path: Option<PathBuf>,
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default = "default_true")]
    pub watch_folder_auto_convert: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir(),
            default_preset: ExportPreset::H264,
            preset_options: PresetOptions::default(),
            overwrite_existing: false,
            watch_folder_path: None,
            watch_folder_enabled: false,
            watch_folder_auto_convert: true,
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.config_dir().join("settings.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        fs::write(path, encoded)
    }
}

pub fn default_output_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(video_dir) = user_dirs.video_dir() {
            return video_dir.join("Aagedal Media Converter");
        }
        return user_dirs.home_dir().join("Aagedal Media Converter");
    }
    PathBuf::from("./output")
}
