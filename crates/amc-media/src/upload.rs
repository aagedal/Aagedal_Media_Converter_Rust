use crate::converter::CancelFlag;
use amc_core::{
    FileZillaServer, RcloneConfig, UploadBackendType, UploadProfile,
    discover_sidecar_files_filtered,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use thiserror::Error;

/// Process-global weak mutex table keyed by normalized remote destination identity
/// so concurrent uploads targeting the exact same remote file serialize safely without leaking.
fn destination_locks() -> &'static Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn acquire_destination_lock(identity_key: &str) -> Arc<Mutex<()>> {
    let mut map = destination_locks()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if map.len() > 256 {
        map.retain(|_, weak| weak.strong_count() > 0);
    }
    if let Some(existing) = map.get(identity_key).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(Mutex::new(()));
    map.insert(identity_key.to_string(), Arc::downgrade(&lock));
    lock
}

fn obscure_secret(rclone_path: &Path, raw: &str) -> Result<String, UploadError> {
    let mut child = Command::new(rclone_path)
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(raw.as_bytes());
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(UploadError::RcloneFailed {
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Builds in-memory `RCLONE_CONFIG_AMC_UPLOAD_*` environment variables for direct protocol profiles
/// (FTP/FTPS, SFTP, SMB, S3) so credentials never appear in process `argv`.
pub fn build_profile_rclone_env(
    rclone_path: &Path,
    profile: &UploadProfile,
) -> Result<Vec<(String, String)>, UploadError> {
    const PREFIX: &str = "RCLONE_CONFIG_AMC_UPLOAD_";
    let mut env = Vec::new();
    match profile.backend {
        UploadBackendType::RcloneRemote => {}
        UploadBackendType::Ftp => {
            env.push((format!("{PREFIX}TYPE"), "ftp".into()));
            env.push((format!("{PREFIX}HOST"), profile.server.trim().into()));
            env.push((format!("{PREFIX}PORT"), profile.effective_port().to_string()));
            env.push((format!("{PREFIX}USER"), profile.username.trim().into()));
            if let Some(pass) = profile.password.as_deref().filter(|p| !p.is_empty()) {
                let obscured = obscure_secret(rclone_path, pass)?;
                env.push((format!("{PREFIX}PASS"), obscured));
            }
            if profile.use_ftps {
                if profile.effective_port() == 990 {
                    env.push((format!("{PREFIX}TLS"), "true".into()));
                } else {
                    env.push((format!("{PREFIX}EXPLICIT_TLS"), "true".into()));
                }
            }
        }
        UploadBackendType::Sftp => {
            env.push((format!("{PREFIX}TYPE"), "sftp".into()));
            env.push((format!("{PREFIX}HOST"), profile.server.trim().into()));
            env.push((format!("{PREFIX}PORT"), profile.effective_port().to_string()));
            env.push((format!("{PREFIX}USER"), profile.username.trim().into()));
            if let Some(key) = profile
                .sftp_key_file
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
            {
                env.push((format!("{PREFIX}KEY_FILE"), key.into()));
                if let Some(pass) = profile.password.as_deref().filter(|p| !p.is_empty()) {
                    let obscured = obscure_secret(rclone_path, pass)?;
                    env.push((format!("{PREFIX}KEY_FILE_PASS"), obscured));
                }
            } else if let Some(pass) = profile.password.as_deref().filter(|p| !p.is_empty()) {
                let obscured = obscure_secret(rclone_path, pass)?;
                env.push((format!("{PREFIX}PASS"), obscured));
            }
        }
        UploadBackendType::Smb => {
            env.push((format!("{PREFIX}TYPE"), "smb".into()));
            env.push((format!("{PREFIX}HOST"), profile.server.trim().into()));
            env.push((format!("{PREFIX}PORT"), profile.effective_port().to_string()));
            env.push((format!("{PREFIX}USER"), profile.username.trim().into()));
            if let Some(pass) = profile.password.as_deref().filter(|p| !p.is_empty()) {
                let obscured = obscure_secret(rclone_path, pass)?;
                env.push((format!("{PREFIX}PASS"), obscured));
            }
            if let Some(domain) = profile
                .smb_domain
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
            {
                env.push((format!("{PREFIX}DOMAIN"), domain.into()));
            }
        }
        UploadBackendType::S3 => {
            env.push((format!("{PREFIX}TYPE"), "s3".into()));
            if let Some(ep) = profile
                .s3_endpoint
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                env.push((format!("{PREFIX}PROVIDER"), "Other".into()));
                env.push((format!("{PREFIX}ENDPOINT"), ep.into()));
            } else {
                env.push((format!("{PREFIX}PROVIDER"), "AWS".into()));
            }
            if let Some(region) = profile
                .s3_region
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                env.push((format!("{PREFIX}REGION"), region.into()));
            }
            if let Some(ak) = profile
                .s3_access_key_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                env.push((format!("{PREFIX}ACCESS_KEY_ID"), ak.into()));
            }
            if let Some(sk) = profile
                .s3_secret_access_key
                .as_deref()
                .filter(|s| !s.is_empty())
            {
                env.push((format!("{PREFIX}SECRET_ACCESS_KEY"), sk.into()));
            }
        }
        UploadBackendType::WebDav => {
            env.push((format!("{PREFIX}TYPE"), "webdav".into()));
            let raw = profile.server.trim();
            let url = if raw.starts_with("http://") || raw.starts_with("https://") {
                raw.to_string()
            } else {
                let scheme = if profile.use_ftps || profile.effective_port() == 443 {
                    "https"
                } else {
                    "http"
                };
                let (host, path_tail) = match raw.find('/') {
                    Some(idx) => (&raw[..idx], &raw[idx..]),
                    None => (raw, ""),
                };
                let has_port = host.rsplit_once(':').is_some_and(|(h, p)| {
                    !h.is_empty() && !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())
                });
                if has_port {
                    format!("{scheme}://{host}{path_tail}")
                } else {
                    format!("{scheme}://{host}:{}{path_tail}", profile.effective_port())
                }
            };
            env.push((format!("{PREFIX}URL"), url));
            env.push((format!("{PREFIX}VENDOR"), "other".into()));
            if !profile.username.trim().is_empty() {
                env.push((format!("{PREFIX}USER"), profile.username.trim().into()));
            }
            if let Some(pass) = profile.password.as_deref().filter(|p| !p.is_empty()) {
                let obscured = obscure_secret(rclone_path, pass)?;
                env.push((format!("{PREFIX}PASS"), obscured));
            }
        }
    }
    Ok(env)
}

fn apply_sanitized_profile_env(cmd: &mut Command, profile_env: &[(String, String)]) {
    // Strip any ambient RCLONE_CONFIG_AMC_UPLOAD_* variables from parent env before injecting ours
    for (k, _) in std::env::vars() {
        if k.to_ascii_uppercase().starts_with("RCLONE_CONFIG_AMC_UPLOAD_") {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in profile_env {
        cmd.env(k, v);
    }
}

fn is_auth_error_stderr(stderr: &str) -> bool {
    let lc = stderr.to_ascii_lowercase();
    lc.contains("authentication failed")
        || lc.contains("login incorrect")
        || lc.contains("530 ")
        || lc.contains("accessdenied")
        || lc.contains("invalidaccesskeyid")
        || lc.contains("signaturedoesnotmatch")
        || lc.contains("permission denied (publickey")
}

/// Tests connectivity to the configured active profile or legacy `rclone` remote via `rclone lsd`.
pub fn test_rclone_connection(
    rclone_path: &Path,
    config: &RcloneConfig,
) -> Result<String, UploadError> {
    let dest = config.destination_spec().ok_or(UploadError::MissingRemote)?;
    let profile_env = if let Some(profile) = config.active_profile() {
        build_profile_rclone_env(rclone_path, profile)?
    } else {
        Vec::new()
    };
    let mut args = vec![
        "lsd".to_string(),
        "--contimeout".into(),
        "10s".into(),
        "--timeout".into(),
        "20s".into(),
        "--retries".into(),
        "1".into(),
    ];
    if config
        .active_profile()
        .is_some_and(|p| p.backend != UploadBackendType::RcloneRemote)
    {
        args.push("--config=".into());
    }
    args.push("--".into());
    args.push(dest.clone());

    let mut cmd = Command::new(rclone_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_sanitized_profile_env(&mut cmd, &profile_env);

    let out = cmd.output()?;
    if out.status.success() {
        let preview = config.effective_destination_preview().unwrap_or(dest);
        Ok(format!("Connected to {preview}"))
    } else {
        Err(UploadError::RcloneFailed {
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct RcloneProgress {
    pub fraction: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub stage: String,
}

#[derive(Debug, Error)]
pub enum UploadError {
    #[error("Failed to start rclone: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Remote name is empty. Configure an rclone remote first.")]
    MissingRemote,
    #[error("Upload cancelled")]
    Cancelled,
    #[error("rclone exited with code {code:?}: {stderr}")]
    RcloneFailed { code: Option<i32>, stderr: String },
}

/// Lists configured `rclone` remotes (`rclone listremotes`), stripping the trailing colon.
pub fn list_rclone_remotes(rclone_path: &Path) -> Result<Vec<String>, UploadError> {
    let out = Command::new(rclone_path)
        .arg("listremotes")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;

    if !out.status.success() {
        return Err(UploadError::RcloneFailed {
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }

    let remotes = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().trim_end_matches(':').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    Ok(remotes)
}

/// Parses an `rclone --stats-one-line` line such as:
/// `2026/12/03 23:00:01 NOTICE: 12.34 MiB / 50.00 MiB, 25%, 4.20 MiB/s, ETA 9s`
pub fn parse_rclone_stats_line(line: &str) -> Option<RcloneProgress> {
    // Scan comma-separated segments for `<number>%` so `%` in filenames (e.g. `%20`) cannot hijack parsing.
    let mut found: Option<(f64, usize)> = None;
    let mut byte_offset = 0usize;
    for part in line.split(',') {
        let trimmed = part.trim();
        if let Some(num_str) = trimmed.strip_suffix('%')
            && let Ok(pct) = num_str.trim().parse::<f64>()
            && pct.is_finite()
        {
            found = Some((pct, byte_offset + part.len()));
            break;
        }
        byte_offset += part.len() + 1;
    }
    let (pct, after_offset) = found?;

    let after_pct = line.get(after_offset..).unwrap_or("");
    let mut speed = None;
    let mut eta = None;
    for part in after_pct.split(',') {
        let p = part.trim();
        if p.contains("/s") {
            speed = Some(p.to_string());
        } else if let Some(rest) = p.strip_prefix("ETA") {
            let e = rest.trim();
            if !e.is_empty() && e != "-" {
                eta = Some(format!("ETA {e}"));
            }
        }
    }

    Some(RcloneProgress {
        fraction: (pct / 100.0).clamp(0.0, 1.0),
        speed,
        eta,
        stage: format!("Uploading ({pct:.0}%)"),
    })
}

/// Runs `rclone copy` for a local file to the configured remote destination with live progress,
/// destination serialization, automatic retries (`config.retry_count`), and cancellation.
pub fn run_rclone_upload<F>(
    rclone_path: &Path,
    local_file: &Path,
    config: &RcloneConfig,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<String, UploadError>
where
    F: FnMut(RcloneProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(UploadError::Cancelled);
    }

    let dest = config.destination_spec().ok_or(UploadError::MissingRemote)?;
    let args = config
        .build_copy_args(local_file)
        .ok_or(UploadError::MissingRemote)?;
    let profile_env = if let Some(profile) = config.active_profile() {
        build_profile_rclone_env(rclone_path, profile)?
    } else {
        Vec::new()
    };

    let file_name = local_file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let identity_key = config.destination_identity_key(file_name);
    let dest_lock = acquire_destination_lock(&identity_key);
    let _dest_guard = dest_lock.lock().unwrap_or_else(|e| e.into_inner());

    let max_attempts = (config.retry_count.min(5) as usize) + 1;
    let mut last_err: Option<UploadError> = None;

    for attempt in 1..=max_attempts {
        if cancel.load(Ordering::Relaxed) {
            return Err(UploadError::Cancelled);
        }
        if attempt > 1 {
            on_progress(RcloneProgress {
                fraction: 0.0,
                speed: None,
                eta: None,
                stage: format!("Retrying upload ({attempt}/{max_attempts})…"),
            });
            std::thread::sleep(Duration::from_millis(750));
            if cancel.load(Ordering::Relaxed) {
                return Err(UploadError::Cancelled);
            }
        }

        let mut cmd = Command::new(rclone_path);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        apply_sanitized_profile_env(&mut cmd, &profile_env);
        let mut child = cmd.spawn()?;

        let (finished, watchdog) =
            crate::converter::spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

        let mut stderr_tail = Vec::new();
        if let Some(err) = child.stderr.take() {
            let mut reader = BufReader::new(err);
            let mut raw = Vec::new();
            loop {
                raw.clear();
                match reader.read_until(b'\n', &mut raw) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    break;
                }
                let line = String::from_utf8_lossy(&raw)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                if let Some(prog) = parse_rclone_stats_line(&line) {
                    on_progress(prog);
                }
                if stderr_tail.len() >= 10 {
                    stderr_tail.remove(0);
                }
                stderr_tail.push(line);
            }
        }

        // Stop watchdog before reaping `child` so PID cannot be recycled and signalled.
        finished.store(true, Ordering::Release);
        let _ = watchdog.join();
        let status = crate::converter::wait_child_cancellable(&mut child, &cancel)?;

        if cancel.load(Ordering::Relaxed) {
            return Err(UploadError::Cancelled);
        }

        if status.success() {
            let preview_dest = config.effective_destination_preview().unwrap_or(dest);
            let final_remote = if local_file.is_dir() {
                preview_dest
            } else if preview_dest.ends_with(':') || preview_dest.ends_with('/') {
                format!("{preview_dest}{file_name}")
            } else {
                format!("{preview_dest}/{file_name}")
            };
            return Ok(final_remote);
        }

        let stderr = stderr_tail.join("\n");
        let auth_failed = is_auth_error_stderr(&stderr);
        last_err = Some(UploadError::RcloneFailed {
            code: status.code(),
            stderr,
        });
        if auth_failed {
            break;
        }
    }

    Err(last_err.unwrap_or(UploadError::RcloneFailed {
        code: None,
        stderr: "Upload failed".into(),
    }))
}

/// Uploads `local_file` and, when `config.upload_sidecars` is enabled, also uploads any
/// matching sibling sidecar files (`.srt`, `.vtt`, `.json`, `.xml`, `.md`, `.edl`, `.csv`).
pub fn run_rclone_upload_with_sidecars<F>(
    rclone_path: &Path,
    local_file: &Path,
    config: &RcloneConfig,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(String, usize), UploadError>
where
    F: FnMut(RcloneProgress),
{
    let primary = run_rclone_upload(rclone_path, local_file, config, cancel.clone(), &mut on_progress)?;
    let mut sidecars_uploaded = 0usize;
    if config.upload_sidecars && local_file.is_file() {
        for sidecar in discover_sidecar_files_filtered(local_file, &config.sidecar_filter) {
            if cancel.load(Ordering::Relaxed) {
                return Err(UploadError::Cancelled);
            }
            // Don't reset primary progress or fail the already-uploaded primary on optional sidecar errors,
            // but propagate explicit cancellation.
            match run_rclone_upload(rclone_path, &sidecar, config, cancel.clone(), |_| {}) {
                Ok(_) => sidecars_uploaded += 1,
                Err(UploadError::Cancelled) => return Err(UploadError::Cancelled),
                Err(_) => {}
            }
        }
    }
    Ok((primary, sidecars_uploaded))
}

/// Creates a new `rclone` remote from an imported FileZilla `sitemanager.xml` server entry.
/// Obscures any plaintext password via `rclone obscure -` over stdin so the password never
/// appears in process `argv` (`/proc/<pid>/cmdline`).
pub fn import_filezilla_server_to_rclone(
    rclone_path: &Path,
    server: &FileZillaServer,
) -> Result<String, UploadError> {
    let mut args = server.rclone_create_args();
    // If a plaintext `pass=<secret>` argument is present, obscure it via stdin first so no
    // plaintext credential ever appears in process argv.
    if let Some(pos) = args.iter().position(|a| a.starts_with("pass=")) {
        let raw_pass = args[pos]
            .strip_prefix("pass=")
            .unwrap_or_default()
            .to_string();
        if !raw_pass.is_empty() {
            let mut obs_child = Command::new(rclone_path)
                .args(["obscure", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            if let Some(mut stdin) = obs_child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(raw_pass.as_bytes());
            }
            let obs_out = obs_child.wait_with_output()?;
            if !obs_out.status.success() {
                return Err(UploadError::RcloneFailed {
                    code: obs_out.status.code(),
                    stderr: format!(
                        "Failed to obscure password safely (refusing plaintext argv fallback): {}",
                        String::from_utf8_lossy(&obs_out.stderr).trim()
                    ),
                });
            }
            let obscured = String::from_utf8_lossy(&obs_out.stdout).trim().to_string();
            if obscured.is_empty() {
                return Err(UploadError::RcloneFailed {
                    code: obs_out.status.code(),
                    stderr: "rclone obscure returned empty output; refusing plaintext argv fallback"
                        .to_string(),
                });
            }
            args[pos] = format!("pass={obscured}");
            args.push("--no-obscure".to_string());
        }
    }
    let out = Command::new(rclone_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if !out.status.success() {
        return Err(UploadError::RcloneFailed {
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(server.rclone_remote_name())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rclone_one_line_stats() {
        let line = "2026/12/03 23:00:01 NOTICE: 12.34 MiB / 50.00 MiB, 25%, 4.20 MiB/s, ETA 9s";
        let p = parse_rclone_stats_line(line).unwrap();
        assert!((p.fraction - 0.25).abs() < 1e-6);
        assert_eq!(p.speed.as_deref(), Some("4.20 MiB/s"));
        assert_eq!(p.eta.as_deref(), Some("ETA 9s"));

        // Percent signs in filenames must not break percentage parsing
        let pct_name = "2026/12/03 23:00:01 NOTICE: my%20clip.mp4: 25 MiB / 50 MiB, 50%, 5.0 MiB/s, ETA 5s";
        let p2 = parse_rclone_stats_line(pct_name).unwrap();
        assert!((p2.fraction - 0.50).abs() < 1e-6);
    }

    #[test]
    fn webdav_url_inserts_port_after_host_not_path() {
        let mut profile = UploadProfile::new_for_backend(UploadBackendType::WebDav);
        profile.server = "cloud.example.com/remote.php/dav/files/alice".into();
        profile.port = 443;
        profile.use_ftps = true;
        let env = build_profile_rclone_env(Path::new("rclone"), &profile).unwrap();
        let url = env
            .iter()
            .find(|(k, _)| k == "RCLONE_CONFIG_AMC_UPLOAD_URL")
            .map(|(_, v)| v.as_str());
        assert_eq!(
            url,
            Some("https://cloud.example.com:443/remote.php/dav/files/alice")
        );
    }
}
