use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
            local_file.to_string_lossy().into_owned(),
            dest,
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
        Some(args)
    }
}

/// Discovers sibling sidecar files (`.srt`, `.vtt`, `.xml`, `.json`, `.md`, `.edl`, `.csv`)
/// matching the stem of `media_file` (ported from Swift `UploadSidecars.swift`).
pub fn discover_sidecar_files(media_file: &Path) -> Vec<PathBuf> {
    let Some(parent) = media_file.parent() else {
        return Vec::new();
    };
    let Some(stem) = media_file.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let full_name = media_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let sidecar_exts = ["srt", "vtt", "ass", "xml", "json", "md", "edl", "csv"];

    let mut found = Vec::new();
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path == media_file {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if !sidecar_exts.contains(&ext.as_str()) {
                continue;
            }
            let matches_stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s == stem || s.starts_with(&format!("{stem}.")));
            let matches_full = !full_name.is_empty() && name.starts_with(&format!("{full_name}."));
            if matches_stem || matches_full {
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
        let trimmed = cleaned.trim_matches('_');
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
    let idx = block.find(&open)?;
    let after = &block[idx + open.len()..];
    let gt = after.find('>')?;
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
                .replace("&quot;", "\""),
        )
    }
}

fn extract_filezilla_pass(block: &str) -> Option<String> {
    let idx = block.find("<Pass")?;
    let after = &block[idx..];
    let gt = after.find('>')?;
    let header = &after[..gt];
    let body = &after[gt + 1..];
    let end = body.find("</Pass>")?;
    let raw = body[..end].trim();
    if raw.is_empty() {
        return None;
    }
    if header.contains("base64") {
        decode_base64_utf8(raw)
    } else {
        Some(raw.to_string())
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
        };
        assert_eq!(
            cfg.destination_spec().as_deref(),
            Some("s3-prod:deliveries/2026")
        );
        let args = cfg.build_copy_args(Path::new("/tmp/master.mov")).unwrap();
        assert_eq!(args[0], "copy");
        assert_eq!(args[2], "s3-prod:deliveries/2026");
        assert!(args.contains(&"--checksum".to_string()));
        assert!(args.contains(&"--bwlimit".to_string()));
        assert!(args.contains(&"20M".to_string()));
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
}
