use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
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
    #[serde(default = "default_true")]
    pub camera_metadata: bool,
    #[serde(default = "default_true")]
    pub subtitles: bool,
    #[serde(default = "default_true")]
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl RcloneConfig {
    /// Returns a normalized rclone remote destination string (`remote:path/to/dir`).
    pub fn destination_spec(&self) -> Option<String> {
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
            if !path.is_file() || path == media_file {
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
            format!("host={}", self.host),
            format!("port={}", self.port),
        ];
        if !self.user.is_empty() {
            args.push(format!("user={}", self.user));
        }
        if let Some(pass) = self.password.as_deref().filter(|p| !p.is_empty()) {
            args.push(format!("pass={pass}"));
        }
        args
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
        let protocol_num = extract_xml_value(block, "Protocol").unwrap_or_else(|| "0".into());
        let (protocol, default_port) = match protocol_num.as_str() {
            "1" => ("sftp".to_string(), 22),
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
            text.replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'"),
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
            raw.replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'"),
        )
    }
}

/// Decodes FileZilla's `1 0 3 pub 6 upload` remote dir format or plain Unix paths.
fn decode_filezilla_remote_dir(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') {
        return Some(trimmed.to_string());
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() >= 4 && parts[0] == "1" {
        let mut segs = Vec::new();
        let mut i = 2usize;
        while i + 1 < parts.len() {
            if parts[i].parse::<usize>().is_ok() {
                segs.push(parts[i + 1]);
                i += 2;
            } else {
                break;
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
    fn builds_rclone_copy_args_and_normalizes_remote() {
        let cfg = RcloneConfig {
            remote_name: "s3-prod:".into(),
            remote_path: "/deliveries/2026".into(),
            bandwidth_limit: Some("20M".into()),
            auto_upload_converted: true,
            verify_checksum: true,
            upload_sidecars: true,
            sidecar_filter: UploadSidecarFilter::default(),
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
}
