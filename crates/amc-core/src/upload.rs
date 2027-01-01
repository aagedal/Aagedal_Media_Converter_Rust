use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn default_retry_count() -> u8 {
    2
}

/// Common AWS S3 regions offered in the Upload Profile S3 configuration picker.
pub const AWS_S3_REGIONS: &[&str] = &[
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "us-west-2",
    "eu-west-1",
    "eu-west-2",
    "eu-central-1",
    "eu-north-1",
    "ap-southeast-1",
    "ap-northeast-1",
    "ap-south-1",
];

/// Supported upload backend types (ported from Swift `UploadModels.swift` + `rclone.conf` compatibility).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UploadBackendType {
    /// Existing named remote in `~/.config/rclone/rclone.conf`.
    #[default]
    RcloneRemote,
    /// Direct FTP or FTPS (explicit TLS) via in-memory `rclone` env config.
    Ftp,
    /// Direct SFTP (password or SSH keyfile) via in-memory `rclone` env config.
    Sftp,
    /// Direct SMB / CIFS share via in-memory `rclone` env config.
    Smb,
    /// Direct Amazon S3 or S3-compatible bucket via in-memory `rclone` env config.
    S3,
    /// Direct WebDAV (HTTP/HTTPS, Nextcloud, OwnCloud, SharePoint, etc.) via in-memory `rclone` env config.
    WebDav,
}

impl UploadBackendType {
    pub const ALL: &'static [Self] = &[
        Self::RcloneRemote,
        Self::Ftp,
        Self::Sftp,
        Self::Smb,
        Self::S3,
        Self::WebDav,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RcloneRemote => "rclone Remote",
            Self::Ftp => "FTP / FTPS",
            Self::Sftp => "SFTP",
            Self::Smb => "SMB / CIFS",
            Self::S3 => "Amazon S3 / Compatible",
            Self::WebDav => "WebDAV (HTTP/HTTPS)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::RcloneRemote => "rclone",
            Self::Ftp => "FTP",
            Self::Sftp => "SFTP",
            Self::Smb => "SMB",
            Self::S3 => "S3",
            Self::WebDav => "WebDAV",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Ftp => 21,
            Self::Sftp => 22,
            Self::Smb => 445,
            Self::WebDav => 443,
            Self::S3 | Self::RcloneRemote => 0,
        }
    }

    pub fn rclone_backend_name(self) -> Option<&'static str> {
        match self {
            Self::RcloneRemote => None,
            Self::Ftp => Some("ftp"),
            Self::Sftp => Some("sftp"),
            Self::Smb => Some("smb"),
            Self::S3 => Some("s3"),
            Self::WebDav => Some("webdav"),
        }
    }
}

/// Named upload destination profile (ported from Swift `UploadProfile` in `UploadModels.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadProfile {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub backend: UploadBackendType,
    /// Named remote from `rclone.conf` when `backend == UploadBackendType::RcloneRemote`.
    #[serde(default)]
    pub remote_name: String,
    /// Server hostname/IP for FTP, SFTP, and SMB backends.
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    /// Password for FTP/SFTP/SMB (stripped from cross-machine settings sync snapshots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub use_ftps: bool,
    /// SFTP SSH private key file path (when set, key auth is used instead of password).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sftp_key_file: Option<String>,
    /// SMB share name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smb_share: Option<String>,
    /// Optional SMB domain/workgroup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smb_domain: Option<String>,
    /// S3 bucket name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_bucket: Option<String>,
    /// S3 AWS region (e.g. `eu-north-1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_region: Option<String>,
    /// Custom S3-compatible endpoint URL (e.g. `https://s3.eu-central-003.backblazeb2.com`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_endpoint: Option<String>,
    /// S3 access key ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_access_key_id: Option<String>,
    /// S3 secret access key (stripped from cross-machine settings sync snapshots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_secret_access_key: Option<String>,
    /// The password and S3 secret live in the desktop keyring (Swift keeps them in the
    /// Keychain), so settings.toml leaves them out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secrets_in_keyring: bool,
    /// This run has read the keyring for the profile, or had nothing to read. Until then an
    /// empty secret means "not loaded yet", not "cleared".
    #[serde(skip)]
    pub keyring_loaded: bool,
}

impl Default for UploadProfile {
    fn default() -> Self {
        Self::new_for_backend(UploadBackendType::Ftp)
    }
}

impl UploadProfile {
    pub fn new_for_backend(backend: UploadBackendType) -> Self {
        let name = match backend {
            UploadBackendType::RcloneRemote => "rclone Remote",
            UploadBackendType::Ftp => "New FTP Profile",
            UploadBackendType::Sftp => "New SFTP Profile",
            UploadBackendType::Smb => "New SMB Profile",
            UploadBackendType::S3 => "New S3 Profile",
            UploadBackendType::WebDav => "New WebDAV Profile",
        };
        Self {
            id: Uuid::new_v4(),
            name: name.to_string(),
            backend,
            remote_name: String::new(),
            server: String::new(),
            port: backend.default_port(),
            username: String::new(),
            password: None,
            remote_path: if matches!(backend, UploadBackendType::Ftp | UploadBackendType::Sftp) {
                "/".to_string()
            } else {
                String::new()
            },
            use_ftps: false,
            sftp_key_file: None,
            smb_share: None,
            smb_domain: None,
            s3_bucket: None,
            s3_region: if backend == UploadBackendType::S3 {
                Some("us-east-1".to_string())
            } else {
                None
            },
            s3_endpoint: None,
            s3_access_key_id: None,
            s3_secret_access_key: None,
            secrets_in_keyring: false,
            keyring_loaded: false,
        }
    }

    pub fn from_filezilla_site(site: &FileZillaSite) -> Self {
        let mut p = Self::new_for_backend(site.suggested_backend);
        let trimmed_name = site.name.trim();
        p.name = if trimmed_name.is_empty() {
            "Imported FileZilla Site".to_string()
        } else {
            trimmed_name.to_string()
        };
        p.server = site.host.clone();
        if let Some(port) = site.port
            && port > 0
        {
            p.port = port;
        }
        p.username = site.username.clone();
        p.password = site.plain_password.clone();
        p.remote_path = if site.remote_path.trim().is_empty() {
            "/".to_string()
        } else {
            site.remote_path.clone()
        };
        p.use_ftps = site.use_ftps;
        p
    }

    pub fn display_label(&self) -> String {
        let base = if self.name.trim().is_empty() {
            "Untitled"
        } else {
            self.name.trim()
        };
        let proto = if self.backend == UploadBackendType::Ftp && self.use_ftps {
            "FTPS"
        } else {
            self.backend.short_label()
        };
        format!("{base} ({proto})")
    }

    pub fn effective_port(&self) -> u16 {
        if self.port > 0 {
            self.port
        } else {
            self.backend.default_port()
        }
    }

    pub fn is_configured(&self) -> bool {
        self.configuration_hint().is_none()
    }

    /// Returns a human-readable hint if required fields for this backend are missing.
    pub fn configuration_hint(&self) -> Option<String> {
        match self.backend {
            UploadBackendType::RcloneRemote => {
                if self.remote_name.trim().trim_end_matches(':').is_empty() {
                    Some("Enter an rclone remote name from rclone.conf.".into())
                } else {
                    None
                }
            }
            UploadBackendType::Ftp => {
                if self.server.trim().is_empty() || self.username.trim().is_empty() {
                    Some("Enter FTP server hostname and username.".into())
                } else {
                    None
                }
            }
            UploadBackendType::Sftp => {
                if self.server.trim().is_empty() || self.username.trim().is_empty() {
                    Some("Enter SFTP server hostname and username.".into())
                } else {
                    None
                }
            }
            UploadBackendType::Smb => {
                if self.server.trim().is_empty()
                    || self.username.trim().is_empty()
                    || self.smb_share.as_deref().map(str::trim).unwrap_or("").is_empty()
                {
                    Some("Enter SMB server hostname, username, and share name.".into())
                } else {
                    None
                }
            }
            UploadBackendType::S3 => {
                if self.s3_bucket.as_deref().map(str::trim).unwrap_or("").is_empty()
                    || self
                        .s3_access_key_id
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                {
                    Some("Enter S3 bucket name and access key ID.".into())
                } else {
                    None
                }
            }
            UploadBackendType::WebDav => {
                if self.server.trim().is_empty() {
                    Some("Enter WebDAV URL or hostname (e.g. https://cloud.example.com/remote.php/dav/files/user).".into())
                } else {
                    None
                }
            }
        }
    }

    /// Human-readable destination preview string for UI display.
    pub fn destination_preview(&self) -> String {
        let clean_path = self.remote_path.trim().trim_start_matches('/');
        match self.backend {
            UploadBackendType::RcloneRemote => {
                let remote = self.remote_name.trim().trim_end_matches(':');
                if remote.is_empty() {
                    "(no remote)".to_string()
                } else if clean_path.is_empty() {
                    format!("{remote}:")
                } else {
                    format!("{remote}:{clean_path}")
                }
            }
            UploadBackendType::Ftp => {
                let scheme = if self.use_ftps { "ftps" } else { "ftp" };
                let host = if self.server.trim().is_empty() {
                    "host"
                } else {
                    self.server.trim()
                };
                format!("{scheme}://{host}:{}/{clean_path}", self.effective_port())
            }
            UploadBackendType::Sftp => {
                let host = if self.server.trim().is_empty() {
                    "host"
                } else {
                    self.server.trim()
                };
                format!("sftp://{host}:{}/{clean_path}", self.effective_port())
            }
            UploadBackendType::Smb => {
                let host = if self.server.trim().is_empty() {
                    "host"
                } else {
                    self.server.trim()
                };
                let share = self.smb_share.as_deref().map(str::trim).unwrap_or("share");
                if clean_path.is_empty() {
                    format!("smb://{host}/{share}")
                } else {
                    format!("smb://{host}/{share}/{clean_path}")
                }
            }
            UploadBackendType::S3 => {
                let bucket = self.s3_bucket.as_deref().map(str::trim).unwrap_or("bucket");
                if clean_path.is_empty() {
                    format!("s3://{bucket}/")
                } else {
                    format!("s3://{bucket}/{clean_path}/")
                }
            }
            UploadBackendType::WebDav => {
                let raw = self.server.trim().trim_end_matches('/');
                let base = if raw.is_empty() {
                    "https://webdav-host".to_string()
                } else if raw.starts_with("http://") || raw.starts_with("https://") {
                    raw.to_string()
                } else {
                    let scheme = if self.use_ftps || self.effective_port() == 443 {
                        "https"
                    } else {
                        "http"
                    };
                    format!("{scheme}://{raw}:{}", self.effective_port())
                };
                if clean_path.is_empty() {
                    base
                } else {
                    format!("{base}/{clean_path}")
                }
            }
        }
    }

    /// Builds the destination spec for `rclone` (`<in_memory_name>:/path` or `<remote>:path`).
    pub fn rclone_destination(&self, in_memory_name: &str) -> Option<String> {
        if !self.is_configured() {
            return None;
        }
        match self.backend {
            UploadBackendType::RcloneRemote => {
                let remote = self.remote_name.trim().trim_end_matches(':');
                let path = self.remote_path.trim().trim_start_matches('/');
                if path.is_empty() {
                    Some(format!("{remote}:"))
                } else {
                    Some(format!("{remote}:{path}"))
                }
            }
            UploadBackendType::Ftp | UploadBackendType::Sftp => {
                let trimmed = self.remote_path.trim();
                let path = if trimmed.is_empty() || trimmed == "/" {
                    "/".to_string()
                } else if trimmed.starts_with('/') {
                    trimmed.to_string()
                } else {
                    format!("/{trimmed}")
                };
                Some(format!("{in_memory_name}:{path}"))
            }
            UploadBackendType::Smb => {
                let share = self.smb_share.as_deref().map(str::trim).unwrap_or("");
                let stripped = self.remote_path.trim().trim_start_matches('/');
                if stripped.is_empty() {
                    Some(format!("{in_memory_name}:{share}"))
                } else {
                    Some(format!("{in_memory_name}:{share}/{stripped}"))
                }
            }
            UploadBackendType::S3 => {
                let bucket = self.s3_bucket.as_deref().map(str::trim).unwrap_or("");
                let stripped = self.remote_path.trim().trim_start_matches('/');
                if stripped.is_empty() {
                    Some(format!("{in_memory_name}:{bucket}"))
                } else {
                    Some(format!("{in_memory_name}:{bucket}/{stripped}"))
                }
            }
            UploadBackendType::WebDav => {
                let stripped = self.remote_path.trim().trim_start_matches('/');
                if stripped.is_empty() {
                    Some(format!("{in_memory_name}:"))
                } else {
                    Some(format!("{in_memory_name}:{stripped}"))
                }
            }
        }
    }

    /// Conservative normalized remote-file identity key (mirrors Swift `UploadDestinationIdentity`)
    /// used to serialize concurrent uploads targeting the exact same remote destination file.
    pub fn destination_identity_key(&self, file_name: &str) -> String {
        let norm_path = |raw: &str| -> String {
            let mut segs: Vec<&str> = Vec::new();
            for s in raw.split('/') {
                match s {
                    "" | "." => {}
                    ".." => {
                        segs.pop();
                    }
                    other => segs.push(other),
                }
            }
            segs.join("/")
        };
        match self.backend {
            UploadBackendType::S3 => {
                let endpoint = self
                    .s3_endpoint
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_else(|| "aws".to_string());
                let bucket = self.s3_bucket.as_deref().map(str::trim).unwrap_or("");
                let p = norm_path(&format!("{bucket}/{}/{file_name}", self.remote_path.trim()));
                format!("s3|{endpoint}|0|{p}")
            }
            UploadBackendType::RcloneRemote => {
                let remote = self
                    .remote_name
                    .trim()
                    .trim_end_matches(':')
                    .to_ascii_lowercase();
                let p = norm_path(&format!("{}/{file_name}", self.remote_path.trim()))
                    .to_ascii_lowercase();
                format!("rclone|{remote}|0|{p}")
            }
            UploadBackendType::Ftp
            | UploadBackendType::Sftp
            | UploadBackendType::Smb
            | UploadBackendType::WebDav => {
                let host = self
                    .server
                    .trim()
                    .trim_matches(|c| matches!(c, '.' | '[' | ']'))
                    .to_ascii_lowercase();
                let port = self.effective_port();
                let share = if self.backend == UploadBackendType::Smb {
                    self.smb_share.as_deref().map(str::trim).unwrap_or("")
                } else {
                    ""
                };
                let p = norm_path(&format!("{share}/{}/{file_name}", self.remote_path.trim()))
                    .to_ascii_lowercase();
                format!("{}|{host}|{port}|{p}", self.backend.short_label())
            }
        }
    }
}

/// Outcome of inspecting a single FileZilla site entry (ported from Swift `FileZillaImporter.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileZillaImportStatus {
    Importable,
    PasswordEncrypted,
    PasswordRequired,
    UnsupportedProtocol(String),
    Invalid(String),
}

impl FileZillaImportStatus {
    pub fn can_import(&self) -> bool {
        matches!(
            self,
            Self::Importable | Self::PasswordEncrypted | Self::PasswordRequired
        )
    }

    pub fn badge_label(&self) -> String {
        match self {
            Self::Importable => "Ready".into(),
            Self::PasswordEncrypted => "Encrypted Password (re-enter)".into(),
            Self::PasswordRequired => "Password Required".into(),
            Self::UnsupportedProtocol(proto) => format!("Unsupported ({proto})"),
            Self::Invalid(reason) => format!("Invalid ({reason})"),
        }
    }
}

/// Rich parsed entry from FileZilla `sitemanager.xml` for interactive import review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileZillaSite {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: Option<u16>,
    pub username: String,
    pub plain_password: Option<String>,
    pub remote_path: String,
    pub suggested_backend: UploadBackendType,
    pub use_ftps: bool,
    pub status: FileZillaImportStatus,
}

/// Sidecar categories that can accompany a media file to an `rclone` destination
/// (ported from Swift `UploadSidecars.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UploadSidecarKind {
    /// Sony `<clip>M01.XML` NonRealTimeMeta, `<clip>.xml`, or generated metadata `.json`/`.md`.
    CameraMetadata,
    /// Subtitle files (`.srt`, `.vtt`, `.ass`).
    Subtitles,
    /// Clip-marker timelines (`.edl`, `.csv`, `.fcpxml`).
    ClipMarkers,
}

impl UploadSidecarKind {
    pub const ALL: &'static [Self] = &[Self::CameraMetadata, Self::Subtitles, Self::ClipMarkers];

    pub fn label(self) -> &'static str {
        match self {
            Self::CameraMetadata => "Camera / Metadata",
            Self::Subtitles => "Subtitles",
            Self::ClipMarkers => "Clip Markers",
        }
    }
}

/// Per-category filter controlling which sibling sidecars are uploaded alongside media files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadSidecarFilter {
    #[serde(default = "crate::default_true")]
    pub camera_metadata: bool,
    #[serde(default = "crate::default_true")]
    pub subtitles: bool,
    #[serde(default = "crate::default_true")]
    pub clip_markers: bool,
}

impl Default for UploadSidecarFilter {
    fn default() -> Self {
        Self {
            camera_metadata: true,
            subtitles: true,
            clip_markers: true,
        }
    }
}

impl UploadSidecarFilter {
    pub fn includes(&self, kind: UploadSidecarKind) -> bool {
        match kind {
            UploadSidecarKind::CameraMetadata => self.camera_metadata,
            UploadSidecarKind::Subtitles => self.subtitles,
            UploadSidecarKind::ClipMarkers => self.clip_markers,
        }
    }

    pub fn toggle(&mut self, kind: UploadSidecarKind) {
        match kind {
            UploadSidecarKind::CameraMetadata => self.camera_metadata = !self.camera_metadata,
            UploadSidecarKind::Subtitles => self.subtitles = !self.subtitles,
            UploadSidecarKind::ClipMarkers => self.clip_markers = !self.clip_markers,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RcloneConfig {
    pub remote_name: String,
    pub remote_path: String,
    pub bandwidth_limit: Option<String>,
    #[serde(default)]
    pub auto_upload_converted: bool,
    #[serde(default)]
    pub verify_checksum: bool,
    #[serde(default)]
    pub upload_sidecars: bool,
    #[serde(default)]
    pub sidecar_filter: UploadSidecarFilter,
    /// Named upload profiles (FTP/FTPS, SFTP, SMB, S3, or rclone.conf remote).
    #[serde(default)]
    pub profiles: Vec<UploadProfile>,
    /// Currently selected profile ID; when `None`, falls back to legacy `remote_name`/`remote_path`.
    #[serde(default)]
    pub active_profile_id: Option<Uuid>,
    /// Number of automatic retries on transient upload failure (`0..=5`).
    #[serde(default = "default_retry_count")]
    pub retry_count: u8,
    /// Automatically mark newly added queue items for upload after conversion.
    #[serde(default)]
    pub upload_default_enabled: bool,
}

impl Default for RcloneConfig {
    fn default() -> Self {
        Self {
            remote_name: String::new(),
            remote_path: String::new(),
            bandwidth_limit: None,
            auto_upload_converted: false,
            verify_checksum: false,
            upload_sidecars: false,
            sidecar_filter: UploadSidecarFilter::default(),
            profiles: Vec::new(),
            active_profile_id: None,
            retry_count: default_retry_count(),
            upload_default_enabled: false,
        }
    }
}

impl RcloneConfig {
    /// Returns the currently active `UploadProfile`, if one is selected and exists.
    pub fn active_profile(&self) -> Option<&UploadProfile> {
        let id = self.active_profile_id?;
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Returns a mutable reference to the active `UploadProfile`.
    pub fn active_profile_mut(&mut self) -> Option<&mut UploadProfile> {
        let id = self.active_profile_id?;
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// Returns a human-readable destination string for the active profile or legacy remote.
    pub fn effective_destination_preview(&self) -> Option<String> {
        if let Some(profile) = self.active_profile() {
            if profile.is_configured() {
                return Some(profile.destination_preview());
            }
            return None;
        }
        self.destination_spec()
    }

    /// Returns `true` when either the active profile or legacy `remote_name` is ready to upload.
    pub fn is_ready(&self) -> bool {
        if let Some(profile) = self.active_profile() {
            profile.is_configured()
        } else {
            self.destination_spec().is_some()
        }
    }

    /// Returns a human-readable hint if upload configuration is incomplete.
    pub fn configuration_hint(&self) -> Option<String> {
        if let Some(profile) = self.active_profile() {
            profile.configuration_hint()
        } else if self.destination_spec().is_none() {
            Some("Add an upload profile or enter an rclone remote name.".into())
        } else {
            None
        }
    }

    /// Returns a normalized remote-file identity key for serializing concurrent uploads.
    pub fn destination_identity_key(&self, file_name: &str) -> String {
        if let Some(profile) = self.active_profile() {
            profile.destination_identity_key(file_name)
        } else {
            let remote = self
                .remote_name
                .trim()
                .trim_end_matches(':')
                .to_ascii_lowercase();
            let path = self
                .remote_path
                .trim()
                .trim_matches('/')
                .to_ascii_lowercase();
            format!("rclone|{remote}|0|{path}/{}", file_name.to_ascii_lowercase())
        }
    }

    /// Mirrors Swift `UploadSidecars.outputUploadWaitsForSubtitles`:
    /// Returns true if post-conversion upload should wait for subtitle generation to finish
    /// (either because subtitles are embedded into the video or because subtitle sidecars are uploaded).
    pub fn output_upload_waits_for_subtitles(
        &self,
        auto_transcribe: bool,
        embed_subtitles: bool,
    ) -> bool {
        auto_transcribe
            && (embed_subtitles || (self.upload_sidecars && self.sidecar_filter.subtitles))
    }

    /// Strips profile passwords and S3 secret access keys before exporting/syncing settings.
    pub fn strip_secrets(&mut self) {
        for profile in &mut self.profiles {
            profile.password = None;
            profile.s3_secret_access_key = None;
            profile.secrets_in_keyring = false;
            profile.keyring_loaded = false;
        }
    }

    /// Restores machine-local profile secrets from `local` onto `self` (matched by profile ID),
    /// with where this machine keeps them.
    pub fn restore_secrets_from(&mut self, local: &RcloneConfig) {
        for profile in &mut self.profiles {
            if let Some(prev) = local.profiles.iter().find(|p| p.id == profile.id) {
                if profile.password.is_none() {
                    profile.password = prev.password.clone();
                }
                if profile.s3_secret_access_key.is_none() {
                    profile.s3_secret_access_key = prev.s3_secret_access_key.clone();
                }
                profile.secrets_in_keyring = prev.secrets_in_keyring;
                profile.keyring_loaded = prev.keyring_loaded;
            } else {
                profile.secrets_in_keyring = false;
                profile.keyring_loaded = false;
            }
        }
    }

    /// Leaves out the secrets kept in the keyring, for writing settings.toml.
    pub fn strip_keyring_secrets(&mut self) {
        for profile in self.profiles.iter_mut().filter(|p| p.secrets_in_keyring) {
            profile.password = None;
            profile.s3_secret_access_key = None;
        }
    }

    /// Keeps where secrets live across an edit made on an older copy of the settings (the
    /// Settings view's), so an edit elsewhere doesn't bring plaintext secrets back.
    pub fn carry_keyring_state_from(&mut self, previous: &RcloneConfig) {
        for profile in &mut self.profiles {
            if let Some(prev) = previous.profiles.iter().find(|p| p.id == profile.id) {
                profile.secrets_in_keyring |= prev.secrets_in_keyring;
                profile.keyring_loaded |= prev.keyring_loaded;
            }
        }
    }

    /// Takes the keyring state a background load or store worked out. Secrets it loaded fill
    /// in only profiles that hadn't been loaded here yet, so a secret cleared meanwhile stays
    /// cleared.
    pub fn merge_keyring_state_from(&mut self, updated: &RcloneConfig) {
        for profile in &mut self.profiles {
            let Some(next) = updated.profiles.iter().find(|p| p.id == profile.id) else {
                continue;
            };
            if !profile.keyring_loaded {
                if profile.password.is_none() {
                    profile.password = next.password.clone();
                }
                if profile.s3_secret_access_key.is_none() {
                    profile.s3_secret_access_key = next.s3_secret_access_key.clone();
                }
            }
            profile.secrets_in_keyring = next.secrets_in_keyring;
            profile.keyring_loaded |= next.keyring_loaded;
        }
    }

    /// `(profile, password, S3 secret)` per profile, to tell whether an edit touched a secret.
    pub fn secret_fingerprint(&self) -> Vec<(Uuid, Option<String>, Option<String>)> {
        self.profiles
            .iter()
            .map(|p| (p.id, p.password.clone(), p.s3_secret_access_key.clone()))
            .collect()
    }

    /// A profile holds a secret settings.toml would still store in plaintext.
    pub fn has_plaintext_secrets(&self) -> bool {
        self.profiles.iter().any(|p| {
            !p.secrets_in_keyring
                && (p.password.as_deref().is_some_and(|s| !s.is_empty())
                    || p.s3_secret_access_key.as_deref().is_some_and(|s| !s.is_empty()))
        })
    }

    /// Returns a normalized rclone remote destination string (`remote:path/to/dir`).
    pub fn destination_spec(&self) -> Option<String> {
        if let Some(profile) = self.active_profile() {
            return profile.rclone_destination("amc_upload");
        }
        let remote = self.remote_name.trim().trim_end_matches(':');
        if remote.is_empty() {
            return None;
        }
        let path = self.remote_path.trim().trim_start_matches('/');
        if path.is_empty() {
            Some(format!("{remote}:"))
        } else {
            Some(format!("{remote}:{path}"))
        }
    }

    pub fn build_copy_args(&self, local_file: &Path) -> Option<Vec<String>> {
        let dest = self.destination_spec()?;
        let mut args = vec![
            "copy".into(),
            "--stats".into(),
            "1s".into(),
            "--stats-one-line".into(),
            "--stats-log-level".into(),
            "NOTICE".into(),
        ];
        if self
            .active_profile()
            .is_some_and(|p| p.backend != UploadBackendType::RcloneRemote)
        {
            args.push("--config=".into());
        }
        if self.verify_checksum {
            args.push("--checksum".into());
        }
        if let Some(bw) = self
            .bandwidth_limit
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            args.push("--bwlimit".into());
            args.push(bw.to_string());
        }
        args.push("--".into());
        args.push(local_file.to_string_lossy().into_owned());
        args.push(dest);
        Some(args)
    }
}

/// Classifies a sidecar file extension into its `UploadSidecarKind`.
pub fn classify_sidecar_kind(path: &Path) -> Option<UploadSidecarKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "xml" | "json" | "md" | "xmp" => Some(UploadSidecarKind::CameraMetadata),
        "srt" | "vtt" | "ass" => Some(UploadSidecarKind::Subtitles),
        "edl" | "csv" | "fcpxml" => Some(UploadSidecarKind::ClipMarkers),
        _ => None,
    }
}

/// Discovers sibling sidecar files matching `media_file` (including Sony `<stem>M01.XML`
/// NonRealTimeMeta sidecars) across all `UploadSidecarKind` categories.
pub fn discover_sidecar_files(media_file: &Path) -> Vec<PathBuf> {
    discover_sidecar_files_filtered(media_file, &UploadSidecarFilter::default())
}

/// Discovers sibling sidecar files matching `media_file` filtered by `UploadSidecarFilter`
/// (ported from Swift `UploadSidecars.swift`).
pub fn discover_sidecar_files_filtered(
    media_file: &Path,
    filter: &UploadSidecarFilter,
) -> Vec<PathBuf> {
    let Some(parent) = media_file.parent() else {
        return Vec::new();
    };
    let Some(stem) = media_file.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let stem_lower = stem.to_ascii_lowercase();
    let sony_nrt_stem = format!("{stem_lower}m01");
    let full_name = media_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let full_lower = full_name.to_ascii_lowercase();

    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let path = entry.path();
            // Reject symlinks so sidecar discovery cannot follow a link outside the media directory.
            let is_regular_file = std::fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_file())
                .unwrap_or(false);
            if !is_regular_file || path == media_file {
                continue;
            }
            let Some(kind) = classify_sidecar_kind(&path) else {
                continue;
            };
            if !filter.includes(kind) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let name_lower = name.to_ascii_lowercase();
            let candidate_stem_lower = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let ext_lower = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();

            let matches_stem = candidate_stem_lower == stem_lower
                || candidate_stem_lower.starts_with(&format!("{stem_lower}."));
            let matches_full =
                !full_lower.is_empty() && name_lower.starts_with(&format!("{full_lower}."));
            let matches_sony_nrt = ext_lower == "xml" && candidate_stem_lower == sony_nrt_stem;

            if matches_stem || matches_full || matches_sony_nrt {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Server entry parsed from FileZilla `sitemanager.xml` (ported from Swift `FileZillaImporter.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileZillaServer {
    pub name: String,
    pub host: String,
    pub port: u16,
    /// `"sftp"` or `"ftp"`
    pub protocol: String,
    pub user: String,
    pub password: Option<String>,
    pub remote_dir: Option<String>,
}

impl FileZillaServer {
    /// Produces a safe `rclone` remote name derived from the FileZilla entry name.
    pub fn rclone_remote_name(&self) -> String {
        let cleaned: String = self
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let trimmed = cleaned.trim_matches(|c| c == '_' || c == '-');
        if trimmed.is_empty() {
            "filezilla_remote".into()
        } else {
            trimmed.to_ascii_lowercase()
        }
    }

    /// Builds `rclone config create` CLI arguments for this server.
    pub fn rclone_create_args(&self) -> Vec<String> {
        let mut args = vec![
            "config".into(),
            "create".into(),
            self.rclone_remote_name(),
            self.protocol.clone(),
        ];
        if self.protocol.eq_ignore_ascii_case("webdav") {
            let host_trimmed = self.host.trim();
            let url = if host_trimmed.starts_with("http://") || host_trimmed.starts_with("https://")
            {
                host_trimmed.to_string()
            } else {
                let scheme = if self.port == 443 { "https" } else { "http" };
                let default_port = if scheme == "https" { 443 } else { 80 };
                let (authority, path_tail) = match host_trimmed.find('/') {
                    Some(idx) => (&host_trimmed[..idx], &host_trimmed[idx..]),
                    None => (host_trimmed, ""),
                };
                let authority_has_port = authority.contains(':') && !authority.ends_with(']');
                if self.port == default_port || self.port == 0 || authority_has_port {
                    format!("{scheme}://{authority}{path_tail}")
                } else {
                    format!("{scheme}://{authority}:{}{path_tail}", self.port)
                }
            };
            args.push(format!("url={url}"));
        } else {
            args.push(format!("host={}", self.host));
            args.push(format!("port={}", self.port));
        }
        if !self.user.is_empty() {
            args.push(format!("user={}", self.user));
        }
        if let Some(pass) = self.password.as_deref().filter(|p| !p.is_empty()) {
            args.push(format!("pass={pass}"));
        }
        args
    }
}

fn filezilla_protocol_display_name(code: i32) -> String {
    match code {
        0 => "FTP".into(),
        1 => "SFTP".into(),
        3 => "FTPS".into(),
        4 => "FTPES".into(),
        6 => "Storj".into(),
        7 => "Storj Grant".into(),
        8 => "OneDrive".into(),
        9 => "WebDAV (HTTP)".into(),
        10 => "WebDAV (HTTPS)".into(),
        11 => "Azure Blob".into(),
        12 => "Swift".into(),
        13 => "Google Cloud".into(),
        14 => "AWS S3".into(),
        15 => "Backblaze B2".into(),
        16 => "Box".into(),
        17 => "Dropbox".into(),
        18 => "Google Drive".into(),
        19 => "OpenStack Swift".into(),
        20 => "Rackspace".into(),
        other => format!("Unknown (code {other})"),
    }
}

fn map_filezilla_protocol(code: i32) -> Option<(UploadBackendType, bool)> {
    match code {
        0 => Some((UploadBackendType::Ftp, false)),
        1 => Some((UploadBackendType::Sftp, false)),
        3 | 4 => Some((UploadBackendType::Ftp, true)),
        9 => Some((UploadBackendType::WebDav, false)),
        10 => Some((UploadBackendType::WebDav, true)),
        _ => None,
    }
}

/// Parses FileZilla's `sitemanager.xml` into rich `FileZillaSite` entries for interactive import review
/// (ported from Swift `FileZillaImporter.swift`).
pub fn parse_filezilla_sites(xml: &str) -> Result<Vec<FileZillaSite>, String> {
    if !xml.contains("<FileZilla3") {
        return Err("This does not appear to be a FileZilla site manager file (<FileZilla3> root missing).".into());
    }
    let mut sites = Vec::new();
    let mut cursor = 0usize;
    while let Some(open_rel) = xml[cursor..].find("<Server>") {
        let start = cursor + open_rel + "<Server>".len();
        let Some(end_rel) = xml[start..].find("</Server>") else {
            break;
        };
        let block = &xml[start..start + end_rel];
        cursor = start + end_rel + "</Server>".len();

        let name = extract_xml_value(block, "Name").unwrap_or_else(|| "Untitled".into());
        let host = extract_xml_value(block, "Host").unwrap_or_default();
        let port = extract_xml_value(block, "Port").and_then(|p| p.parse::<u16>().ok());
        let username = extract_xml_value(block, "User").unwrap_or_default();
        let protocol_code = extract_xml_value(block, "Protocol")
            .and_then(|p| p.parse::<i32>().ok())
            .unwrap_or(0);
        let logon_type = extract_xml_value(block, "Logontype")
            .and_then(|l| l.parse::<i32>().ok())
            .unwrap_or(1);
        let remote_path = extract_xml_value(block, "RemoteDir")
            .and_then(|raw| decode_filezilla_remote_dir(&raw))
            .unwrap_or_else(|| "/".into());

        let Some((backend, use_ftps)) = map_filezilla_protocol(protocol_code) else {
            sites.push(FileZillaSite {
                id: Uuid::new_v4(),
                name,
                host,
                port,
                username,
                plain_password: None,
                remote_path,
                suggested_backend: UploadBackendType::Ftp,
                use_ftps: false,
                status: FileZillaImportStatus::UnsupportedProtocol(filezilla_protocol_display_name(
                    protocol_code,
                )),
            });
            continue;
        };

        if host.trim().is_empty() {
            sites.push(FileZillaSite {
                id: Uuid::new_v4(),
                name,
                host,
                port,
                username,
                plain_password: None,
                remote_path,
                suggested_backend: backend,
                use_ftps,
                status: FileZillaImportStatus::Invalid("Missing host".into()),
            });
            continue;
        }

        let (plain_password, status) = resolve_filezilla_password(block, logon_type);
        sites.push(FileZillaSite {
            id: Uuid::new_v4(),
            name,
            host,
            port,
            username,
            plain_password,
            remote_path,
            suggested_backend: backend,
            use_ftps,
            status,
        });
    }
    Ok(sites)
}

fn resolve_filezilla_password(block: &str, logon_type: i32) -> (Option<String>, FileZillaImportStatus) {
    // Logontype: 0=Anonymous, 1=Normal, 2=Ask, 3=Interactive, 4=Account, 5=Key file (SFTP)
    match logon_type {
        0 | 5 => return (None, FileZillaImportStatus::Importable),
        2 | 3 => return (None, FileZillaImportStatus::PasswordRequired),
        _ => {}
    }

    let mut search_from = 0usize;
    let after = loop {
        let Some(rel) = block[search_from..].find("<Pass") else {
            return (None, FileZillaImportStatus::PasswordRequired);
        };
        let pos = search_from + rel + "<Pass".len();
        let next = block.as_bytes().get(pos).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            break &block[search_from + rel..];
        }
        search_from = pos;
    };
    let Some(gt) = after.find('>') else {
        return (None, FileZillaImportStatus::PasswordRequired);
    };
    let header = &after[..gt];
    if header.trim_end().ends_with('/') {
        return (None, FileZillaImportStatus::PasswordRequired);
    }
    let body = &after[gt + 1..];
    let Some(end) = body.find("</Pass>") else {
        return (None, FileZillaImportStatus::PasswordRequired);
    };
    let raw = body[..end].trim();
    let header_lc = header.to_ascii_lowercase();
    if header_lc.contains("encoding=") {
        if header_lc.contains("base64") {
            match decode_base64_utf8(raw) {
                Some(decoded) => (Some(decoded), FileZillaImportStatus::Importable),
                None => (None, FileZillaImportStatus::PasswordRequired),
            }
        } else {
            // "crypt", "aes256", or any encrypted encoding
            (None, FileZillaImportStatus::PasswordEncrypted)
        }
    } else if raw.is_empty() {
        (None, FileZillaImportStatus::Importable)
    } else {
        let plain = raw
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        (Some(plain), FileZillaImportStatus::Importable)
    }
}

/// Parses FileZilla's `sitemanager.xml` into importable FTP/SFTP server definitions.
pub fn parse_filezilla_sitemanager_xml(xml: &str) -> Vec<FileZillaServer> {
    let mut servers = Vec::new();
    let mut cursor = 0usize;
    while let Some(open_rel) = xml[cursor..].find("<Server>") {
        let start = cursor + open_rel + "<Server>".len();
        let Some(end_rel) = xml[start..].find("</Server>") else {
            break;
        };
        let block = &xml[start..start + end_rel];
        cursor = start + end_rel + "</Server>".len();

        let host = extract_xml_value(block, "Host").unwrap_or_default();
        if host.is_empty() {
            continue;
        }
        let protocol_code = extract_xml_value(block, "Protocol")
            .and_then(|p| p.parse::<i32>().ok())
            .unwrap_or(0);
        let Some((backend, use_ftps)) = map_filezilla_protocol(protocol_code) else {
            continue;
        };
        let (protocol, default_port) = match backend {
            UploadBackendType::Sftp => ("sftp".to_string(), 22),
            UploadBackendType::WebDav => (
                "webdav".to_string(),
                if use_ftps { 443 } else { 80 },
            ),
            _ => ("ftp".to_string(), 21),
        };
        let port = extract_xml_value(block, "Port")
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        let name = extract_xml_value(block, "Name").unwrap_or_else(|| host.clone());
        let user = extract_xml_value(block, "User").unwrap_or_default();
        let password = extract_filezilla_pass(block);
        let remote_dir = extract_xml_value(block, "RemoteDir")
            .and_then(|raw| decode_filezilla_remote_dir(&raw));

        servers.push(FileZillaServer {
            name,
            host,
            port,
            protocol,
            user,
            password,
            remote_dir,
        });
    }
    servers
}

fn extract_xml_value(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut search_from = 0usize;
    let after = loop {
        let rel = block[search_from..].find(&open)?;
        let pos = search_from + rel + open.len();
        let next = block.as_bytes().get(pos).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            break &block[pos..];
        }
        search_from = pos;
    };
    let gt = after.find('>')?;
    if after[..gt].trim_end().ends_with('/') {
        return None;
    }
    let body = &after[gt + 1..];
    let end = body.find(&close)?;
    let text = body[..end].trim();
    if text.is_empty() {
        None
    } else {
        Some(
            text.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        )
    }
}

fn extract_filezilla_pass(block: &str) -> Option<String> {
    let mut search_from = 0usize;
    let after = loop {
        let rel = block[search_from..].find("<Pass")?;
        let pos = search_from + rel + "<Pass".len();
        let next = block.as_bytes().get(pos).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            break &block[search_from + rel..];
        }
        search_from = pos;
    };
    let gt = after.find('>')?;
    let header = &after[..gt];
    if header.trim_end().ends_with('/') {
        return None;
    }
    let body = &after[gt + 1..];
    let end = body.find("</Pass>")?;
    let raw = body[..end].trim();
    if raw.is_empty() {
        return None;
    }
    let header_lc = header.to_ascii_lowercase();
    if header_lc.contains("crypt") {
        // Master-password encrypted FileZilla credentials cannot be decrypted without the master key.
        None
    } else if header_lc.contains("base64") {
        decode_base64_utf8(raw)
    } else {
        Some(
            raw.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        )
    }
}

/// Decodes FileZilla's `<type> <prefix_len> [<prefix>] <len1> <seg1> <len2> <seg2> …` remote dir format
/// (length-aware so folder names containing spaces or non-ASCII characters are preserved) or plain Unix paths.
pub fn decode_filezilla_remote_dir(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') {
        return Some(trimmed.to_string());
    }
    let tokens: Vec<&str> = trimmed.split(' ').collect();
    if tokens.len() >= 2
        && tokens[0].parse::<i32>().is_ok()
        && let Ok(prefix_len) = tokens[1].parse::<usize>()
    {
        if tokens.len() == 2 && prefix_len == 0 {
            return Some("/".to_string());
        }
        let mut i = 2usize;
        // Skip optional prefix tokens when prefix_len > 0 (e.g. VMS/DOS drive prefix).
        if prefix_len > 0 {
            let mut prefix = String::new();
            while i < tokens.len() && prefix.chars().count() < prefix_len {
                if !prefix.is_empty() {
                    prefix.push(' ');
                }
                prefix.push_str(tokens[i]);
                i += 1;
            }
        }
        let mut segs = Vec::new();
        while i < tokens.len() {
            let Ok(char_len) = tokens[i].parse::<usize>() else {
                break;
            };
            i += 1;
            let mut consumed = String::new();
            while i < tokens.len() && consumed.chars().count() < char_len {
                if !consumed.is_empty() {
                    consumed.push(' ');
                }
                consumed.push_str(tokens[i]);
                i += 1;
            }
            if !consumed.is_empty() {
                segs.push(consumed);
            }
        }
        if !segs.is_empty() {
            return Some(format!("/{}", segs.join("/")));
        }
    }
    Some(trimmed.to_string())
}

fn decode_base64_utf8(input: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyring_secrets_stay_out_of_the_file_and_survive_stale_edits() {
        let mut stored = UploadProfile::new_for_backend(UploadBackendType::Sftp);
        stored.password = Some("hunter2".into());
        stored.secrets_in_keyring = true;
        stored.keyring_loaded = true;
        let mut plain = UploadProfile::new_for_backend(UploadBackendType::S3);
        plain.s3_secret_access_key = Some("aws".into());
        let cfg = RcloneConfig {
            profiles: vec![stored.clone(), plain.clone()],
            ..Default::default()
        };
        assert!(cfg.has_plaintext_secrets());

        let mut file = cfg.clone();
        file.strip_keyring_secrets();
        assert_eq!(file.profiles[0].password, None);
        assert_eq!(file.profiles[1].s3_secret_access_key.as_deref(), Some("aws"));
        // The marker is saved; the load state isn't.
        let toml = toml::to_string(&file).unwrap();
        assert!(toml.contains("secrets_in_keyring = true"));
        assert!(!toml.contains("keyring_loaded"));

        // An edit from a copy made before the secrets moved keeps them in the keyring.
        let mut stale = cfg.clone();
        stale.profiles[0].secrets_in_keyring = false;
        stale.profiles[0].keyring_loaded = false;
        stale.carry_keyring_state_from(&cfg);
        assert!(stale.profiles[0].secrets_in_keyring && stale.profiles[0].keyring_loaded);

        // Loaded secrets fill in only profiles not loaded yet.
        let mut fresh = cfg.clone();
        fresh.profiles[0].password = None;
        fresh.profiles[0].keyring_loaded = false;
        fresh.merge_keyring_state_from(&cfg);
        assert_eq!(fresh.profiles[0].password.as_deref(), Some("hunter2"));
        let mut cleared = cfg.clone();
        cleared.profiles[0].password = None;
        cleared.merge_keyring_state_from(&cfg);
        assert_eq!(cleared.profiles[0].password, None);

        // Sync snapshots never carry the marker.
        let mut snapshot = cfg.clone();
        snapshot.strip_secrets();
        assert!(!snapshot.profiles[0].secrets_in_keyring);
        snapshot.restore_secrets_from(&cfg);
        assert!(snapshot.profiles[0].secrets_in_keyring);
    }

    #[test]
    fn builds_rclone_copy_args_and_normalizes_remote() {
        let cfg = RcloneConfig {
            remote_name: "s3-prod:".into(),
            remote_path: "/deliveries/2026".into(),
            bandwidth_limit: Some("20M".into()),
            auto_upload_converted: true,
            verify_checksum: true,
            upload_sidecars: true,
            sidecar_filter: UploadSidecarFilter::default(),
            ..Default::default()
        };
        assert_eq!(
            cfg.destination_spec().as_deref(),
            Some("s3-prod:deliveries/2026")
        );
        let args = cfg.build_copy_args(Path::new("/tmp/master.mov")).unwrap();
        assert_eq!(args[0], "copy");
        assert!(args.contains(&"--checksum".to_string()));
        assert!(args.contains(&"--bwlimit".to_string()));
        assert!(args.contains(&"20M".to_string()));
        let dd_idx = args.iter().position(|a| a == "--").expect("missing --");
        assert_eq!(args[dd_idx + 1], "/tmp/master.mov");
        assert_eq!(args[dd_idx + 2], "s3-prod:deliveries/2026");
    }

    #[test]
    fn parses_filezilla_sitemanager_xml_with_base64_pass() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FileZilla3>
  <Servers>
    <Server>
      <Host>upload.studio.example</Host>
      <Port>2222</Port>
      <Protocol>1</Protocol>
      <User>editor</User>
      <Pass encoding="base64">c2VjcmV0MTIz</Pass>
      <Name>Studio SFTP</Name>
      <RemoteDir>1 0 6 ingest 5 daily</RemoteDir>
    </Server>
  </Servers>
</FileZilla3>"#;
        let servers = parse_filezilla_sitemanager_xml(xml);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].protocol, "sftp");
        assert_eq!(servers[0].port, 2222);
        assert_eq!(servers[0].password.as_deref(), Some("secret123"));
        assert_eq!(servers[0].remote_dir.as_deref(), Some("/ingest/daily"));
        assert_eq!(servers[0].rclone_remote_name(), "studio_sftp");
    }

    #[test]
    fn discovers_sony_m01_xml_and_filters_sidecar_categories() {
        let dir = std::env::temp_dir().join("amc_upload_sidecar_filter_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let clip = dir.join("C0042.MXF");
        let sony_xml = dir.join("C0042M01.XML");
        let srt = dir.join("C0042.en.srt");
        let edl = dir.join("C0042.edl");
        let unrelated = dir.join("C0099M01.XML");

        for p in [&clip, &sony_xml, &srt, &edl, &unrelated] {
            std::fs::write(p, b"test").unwrap();
        }

        let all = discover_sidecar_files(&clip);
        assert_eq!(all.len(), 3);
        assert!(all.contains(&sony_xml));
        assert!(all.contains(&srt));
        assert!(all.contains(&edl));
        assert!(!all.contains(&unrelated));

        let only_camera = discover_sidecar_files_filtered(
            &clip,
            &UploadSidecarFilter {
                camera_metadata: true,
                subtitles: false,
                clip_markers: false,
            },
        );
        assert_eq!(only_camera, vec![sony_xml]);

        let only_subs_and_edl = discover_sidecar_files_filtered(
            &clip,
            &UploadSidecarFilter {
                camera_metadata: false,
                subtitles: true,
                clip_markers: true,
            },
        );
        assert_eq!(only_subs_and_edl.len(), 2);
        assert!(only_subs_and_edl.contains(&srt));
        assert!(only_subs_and_edl.contains(&edl));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filezilla_xml_handles_tag_boundaries_apos_and_crypt_passwords() {
        let xml = r#"<Servers><Server>
            <HostKey>should-not-match</HostKey>
            <Host>ftp.example.com</Host>
            <Port>22</Port>
            <Protocol>1</Protocol>
            <Name>Bob&apos;s Server</Name>
            <User>alice</User>
            <Pass encoding="crypt">enc-blob-1234</Pass>
        </Server></Servers>"#;
        let servers = parse_filezilla_sitemanager_xml(xml);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].host, "ftp.example.com");
        assert_eq!(servers[0].name, "Bob's Server");
        assert_eq!(servers[0].password, None);
    }

    #[test]
    fn parses_rich_filezilla_sites_with_spaces_ftps_and_unsupported_protocols() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FileZilla3>
  <Servers>
    <Server>
      <Host>ftps.studio.example</Host>
      <Port>21</Port>
      <Protocol>4</Protocol>
      <Logontype>1</Logontype>
      <User>ingest</User>
      <Pass encoding="base64">cGFzcw==</Pass>
      <Name>Broadcast FTPS</Name>
      <RemoteDir>1 0 11 Daily Clips 6 Export</RemoteDir>
    </Server>
    <Server>
      <Host>webdav.example.com</Host>
      <Port>443</Port>
      <Protocol>10</Protocol>
      <Logontype>1</Logontype>
      <User>davuser</User>
      <Pass encoding="base64">ZGF2cGFzcw==</Pass>
      <Name>Studio WebDAV</Name>
    </Server>
    <Server>
      <Host>dropbox.example.com</Host>
      <Port>443</Port>
      <Protocol>15</Protocol>
      <Name>Unsupported Cloud</Name>
    </Server>
    <Server>
      <Host>ask.example.com</Host>
      <Port>22</Port>
      <Protocol>1</Protocol>
      <Logontype>2</Logontype>
      <User>ops</User>
      <Name>Ask SFTP</Name>
    </Server>
  </Servers>
</FileZilla3>"#;
        let sites = parse_filezilla_sites(xml).expect("valid FileZilla3 XML");
        assert_eq!(sites.len(), 4);
        assert_eq!(sites[0].suggested_backend, UploadBackendType::Ftp);
        assert!(sites[0].use_ftps);
        assert_eq!(sites[0].plain_password.as_deref(), Some("pass"));
        assert_eq!(sites[0].remote_path, "/Daily Clips/Export");
        assert_eq!(sites[0].status, FileZillaImportStatus::Importable);

        assert_eq!(sites[1].suggested_backend, UploadBackendType::WebDav);
        assert_eq!(sites[1].status, FileZillaImportStatus::Importable);
        assert!(sites[1].status.can_import());

        assert!(matches!(
            sites[2].status,
            FileZillaImportStatus::UnsupportedProtocol(_)
        ));
        assert!(!sites[2].status.can_import());

        assert_eq!(sites[3].status, FileZillaImportStatus::PasswordRequired);
        assert!(sites[3].status.can_import());

        let profile = UploadProfile::from_filezilla_site(&sites[0]);
        assert_eq!(profile.display_label(), "Broadcast FTPS (FTPS)");
        assert_eq!(
            profile.destination_preview(),
            "ftps://ftps.studio.example:21/Daily Clips/Export"
        );
        let dav_profile = UploadProfile::from_filezilla_site(&sites[1]);
        assert_eq!(dav_profile.backend, UploadBackendType::WebDav);
        assert!(dav_profile.destination_preview().starts_with("https://webdav.example.com"));
    }

    #[test]
    fn upload_profile_identity_and_subtitle_wait_policy() {
        let mut s3 = UploadProfile::new_for_backend(UploadBackendType::S3);
        s3.name = "Deliveries".into();
        s3.s3_bucket = Some("my-bucket".into());
        s3.s3_access_key_id = Some("AKIA123".into());
        s3.s3_secret_access_key = Some("supersecret".into());
        s3.remote_path = "/masters/./2026".into();
        assert!(s3.is_configured());
        assert_eq!(s3.destination_preview(), "s3://my-bucket/masters/./2026/");
        assert_eq!(
            s3.destination_identity_key("clip.mov"),
            "s3|aws|0|my-bucket/masters/2026/clip.mov"
        );

        let mut cfg = RcloneConfig {
            upload_sidecars: true,
            sidecar_filter: UploadSidecarFilter {
                camera_metadata: false,
                subtitles: true,
                clip_markers: false,
            },
            profiles: vec![s3.clone()],
            active_profile_id: Some(s3.id),
            ..Default::default()
        };
        // Must wait for subtitles even when embed_subtitles is false if subtitle sidecars are uploaded
        assert!(cfg.output_upload_waits_for_subtitles(true, false));
        assert!(!cfg.output_upload_waits_for_subtitles(false, false));

        // Secret stripping/restoring for settings sync
        let original = cfg.clone();
        cfg.strip_secrets();
        assert_eq!(cfg.profiles[0].s3_secret_access_key, None);
        cfg.restore_secrets_from(&original);
        assert_eq!(
            cfg.profiles[0].s3_secret_access_key.as_deref(),
            Some("supersecret")
        );
    }

    #[test]
    fn decodes_filezilla_root_prefixed_and_non_ascii_remote_dirs() {
        assert_eq!(decode_filezilla_remote_dir("1 0"), Some("/".to_string()));
        assert_eq!(
            decode_filezilla_remote_dir("1 0 8 ÆØÅÆØÅ a 6 Export"),
            Some("/ÆØÅÆØÅ a/Export".to_string())
        );
        assert_eq!(
            decode_filezilla_remote_dir("8 2 C: 5 Users 6 Render"),
            Some("/Users/Render".to_string())
        );
    }

    #[test]
    fn filezilla_webdav_places_port_before_path() {
        let srv = FileZillaServer {
            name: "NAS".into(),
            protocol: "webdav".into(),
            host: "cloud.example.com/dav".into(),
            port: 8443,
            user: "alice".into(),
            password: None,
            remote_dir: None,
        };
        let args = srv.rclone_create_args();
        assert!(
            args.iter()
                .any(|a| a == "url=http://cloud.example.com:8443/dav"),
            "unexpected args: {args:?}"
        );
    }
}
