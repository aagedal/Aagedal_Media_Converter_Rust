use crate::converter::CancelFlag;
use amc_core::{FileZillaServer, RcloneConfig, discover_sidecar_files_filtered};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use thiserror::Error;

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

/// Runs `rclone copy` for a local file to the configured remote destination with live progress & cancellation.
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

    let mut child = Command::new(rclone_path)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let (finished, watchdog) =
        crate::converter::spawn_cancel_watchdog(child.id(), Arc::clone(&cancel));

    let mut stderr_tail = Vec::new();
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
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
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let status = child.wait()?;

    if cancel.load(Ordering::Relaxed) {
        return Err(UploadError::Cancelled);
    }

    if !status.success() {
        return Err(UploadError::RcloneFailed {
            code: status.code(),
            stderr: stderr_tail.join("\n"),
        });
    }

    // `rclone copy <dir> <dest>` copies directory contents directly into `<dest>`;
    // `rclone copy <file> <dest>` places `<file_name>` under `<dest>`.
    let final_remote = if local_file.is_dir() {
        dest
    } else {
        let file_name = local_file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if dest.ends_with(':') || dest.ends_with('/') {
            format!("{dest}{file_name}")
        } else {
            format!("{dest}/{file_name}")
        }
    };

    Ok(final_remote)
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
            let _ = run_rclone_upload(rclone_path, &sidecar, config, cancel.clone(), &mut on_progress)?;
            sidecars_uploaded += 1;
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
        let raw_pass = args[pos].trim_start_matches("pass=").to_string();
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
            if obs_out.status.success() {
                let obscured = String::from_utf8_lossy(&obs_out.stdout).trim().to_string();
                if !obscured.is_empty() {
                    args[pos] = format!("pass={obscured}");
                    args.push("--obscure=false".to_string());
                }
            }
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
}
