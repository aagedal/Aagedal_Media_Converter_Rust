use crate::filename::DEFAULT_FILENAME_TEMPLATE;
use crate::preset::{ExportPreset, PresetOptions};
use crate::upload::RcloneConfig;
use directories::{ProjectDirs, UserDirs};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum YtDlpQuality {
    #[default]
    Best,
    Best1080p,
    Best720p,
    AudioMp3,
    AudioM4a,
    AudioOpus,
}

impl YtDlpQuality {
    pub const ALL: &'static [Self] = &[
        Self::Best,
        Self::Best1080p,
        Self::Best720p,
        Self::AudioMp3,
        Self::AudioM4a,
        Self::AudioOpus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Best Video + Audio",
            Self::Best1080p => "1080p Max",
            Self::Best720p => "720p Max",
            Self::AudioMp3 => "Audio (MP3)",
            Self::AudioM4a => "Audio (M4A)",
            Self::AudioOpus => "Audio (Opus)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub output_dir: PathBuf,
    #[serde(default = "default_download_dir")]
    pub download_dir: PathBuf,
    #[serde(default = "default_filename_template")]
    pub filename_template: String,
    pub default_preset: ExportPreset,
    pub preset_options: PresetOptions,
    pub overwrite_existing: bool,
    #[serde(default)]
    pub watch_folder_path: Option<PathBuf>,
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default = "default_true")]
    pub watch_folder_auto_convert: bool,
    #[serde(default)]
    pub ytdlp_quality: YtDlpQuality,
    #[serde(default = "default_true")]
    pub ytdlp_auto_enqueue: bool,
    #[serde(default)]
    pub ffmpeg_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ffprobe_path_override: Option<PathBuf>,
    #[serde(default)]
    pub ytdlp_path_override: Option<PathBuf>,
    #[serde(default)]
    pub whisper_path_override: Option<PathBuf>,
    #[serde(default)]
    pub whisper_model_path: Option<PathBuf>,
    #[serde(default)]
    pub rclone_path_override: Option<PathBuf>,
    #[serde(default)]
    pub rclone: RcloneConfig,
}

fn default_true() -> bool {
    true
}

fn default_filename_template() -> String {
    DEFAULT_FILENAME_TEMPLATE.to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir(),
            download_dir: default_download_dir(),
            filename_template: default_filename_template(),
            default_preset: ExportPreset::H264,
            preset_options: PresetOptions::default(),
            overwrite_existing: false,
            watch_folder_path: None,
            watch_folder_enabled: false,
            watch_folder_auto_convert: true,
            ytdlp_quality: YtDlpQuality::Best,
            ytdlp_auto_enqueue: true,
            ffmpeg_path_override: None,
            ffprobe_path_override: None,
            ytdlp_path_override: None,
            whisper_path_override: None,
            whisper_model_path: None,
            rclone_path_override: None,
            rclone: RcloneConfig::default(),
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

pub fn default_download_dir() -> PathBuf {
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(dl_dir) = user_dirs.download_dir() {
            return dl_dir.join("Aagedal Media Converter");
        }
        return user_dirs.home_dir().join("Downloads");
    }
    PathBuf::from("./downloads")
}
