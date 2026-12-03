use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RcloneConfig {
    pub remote_name: String,
    pub remote_path: String,
    pub bandwidth_limit: Option<String>,
    #[serde(default)]
    pub auto_upload_converted: bool,
    #[serde(default)]
    pub verify_checksum: bool,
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
}
