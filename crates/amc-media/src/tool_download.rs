//! Automatic runtime downloader & updater for `yt-dlp` and `deno` (SwiftUI parity).
//!
//! Stores binaries in the user-writable [`managed_tools_dir`] (`<data_local_dir>/bin`), so
//! automatic installation and updates work cleanly even when Aagedal Media Converter runs from
//! a read-only AppImage, Flatpak (`/app`), or signed macOS `.app` bundle.

use crate::binaries::{MediaBinaries, managed_tools_dir, probe_tool_version};
use crate::converter::CancelFlag;
use crate::diagnostics::inspect_binary_architecture;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedTool {
    YtDlp,
    Deno,
}

impl ManagedTool {
    pub fn binary_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "deno",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "Deno JS Runtime",
        }
    }

    /// Rough expected download size in bytes for progress bar estimation.
    pub fn approx_download_bytes(self) -> u64 {
        match self {
            Self::YtDlp => 34 * 1024 * 1024,
            Self::Deno => 48 * 1024 * 1024,
        }
    }

    pub fn is_zip_archive(self) -> bool {
        matches!(self, Self::Deno)
    }

    pub fn download_url(self) -> Option<&'static str> {
        download_url_for(self, std::env::consts::OS, std::env::consts::ARCH)
    }

    pub fn managed_path(self) -> PathBuf {
        managed_tools_dir().join(format!("{}{}", self.binary_name(), std::env::consts::EXE_SUFFIX))
    }
}

/// Returns the official upstream GitHub release download URL for a managed tool on `(os, arch)`.
pub fn download_url_for(tool: ManagedTool, os: &str, arch: &str) -> Option<&'static str> {
    match (tool, os, arch) {
        (ManagedTool::YtDlp, "linux", "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
        }
        (ManagedTool::YtDlp, "linux", "aarch64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
        }
        (ManagedTool::YtDlp, "macos", "aarch64" | "x86_64") => {
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
        }
        (ManagedTool::Deno, "linux", "x86_64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip")
        }
        (ManagedTool::Deno, "linux", "aarch64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip")
        }
        (ManagedTool::Deno, "macos", "aarch64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip")
        }
        (ManagedTool::Deno, "macos", "x86_64") => {
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-apple-darwin.zip")
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct ToolDownloadProgress {
    pub tool: ManagedTool,
    pub fraction: f64,
    pub downloaded_bytes: u64,
    pub approx_total_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedToolInstallResult {
    pub tool: ManagedTool,
    pub path: PathBuf,
    pub version: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Error)]
pub enum ToolDownloadError {
    #[error("Automatic download is not supported for {tool} on {os}/{arch}")]
    UnsupportedPlatform {
        tool: &'static str,
        os: &'static str,
        arch: &'static str,
    },
    #[error("Download cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Failed to download {tool}: {detail}")]
    DownloadFailed { tool: &'static str, detail: String },
    #[error("Failed to extract {tool} archive: {detail}")]
    ExtractFailed { tool: &'static str, detail: String },
    #[error("Downloaded {tool} binary failed verification: {detail}")]
    VerificationFailed { tool: &'static str, detail: String },
}

/// Downloads and atomically installs `tool` (`yt-dlp` or `deno`) into [`managed_tools_dir`].
pub fn download_managed_tool<F>(
    tool: ManagedTool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<ManagedToolInstallResult, ToolDownloadError>
where
    F: FnMut(ToolDownloadProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(ToolDownloadError::Cancelled);
    }

    let url = tool.download_url().ok_or(ToolDownloadError::UnsupportedPlatform {
        tool: tool.display_name(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    })?;

    let dir = managed_tools_dir();
    fs::create_dir_all(&dir)?;

    let unique = uuid::Uuid::new_v4().simple().to_string();
    let download_part = dir.join(format!(".{}.amc-dl-{unique}.part", tool.binary_name()));
    let staged_bin = dir.join(format!(".{}.amc-bin-{unique}.tmp", tool.binary_name()));
    let dest = tool.managed_path();
    let expected = tool.approx_download_bytes().max(1);

    on_progress(ToolDownloadProgress {
        tool,
        fraction: 0.0,
        downloaded_bytes: 0,
        approx_total_bytes: expected,
        stage: format!("Downloading {}…", tool.display_name()),
    });

    let mut child = Command::new("curl")
        .args([
            "-fL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "2",
            "--connect-timeout",
            "20",
            "--silent",
            "--show-error",
            "-o",
        ])
        .arg(&download_part)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ToolDownloadError::DownloadFailed {
            tool: tool.display_name(),
            detail: format!("Failed to start curl: {e}"),
        })?;

    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&download_part);
            return Err(ToolDownloadError::Cancelled);
        }
        if let Ok(meta) = fs::metadata(&download_part) {
            let bytes = meta.len();
            let frac = (bytes as f64 / expected as f64).clamp(0.0, 0.92);
            on_progress(ToolDownloadProgress {
                tool,
                fraction: frac,
                downloaded_bytes: bytes,
                approx_total_bytes: expected,
                stage: format!("Downloading {}…", tool.display_name()),
            });
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => thread::sleep(std::time::Duration::from_millis(120)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&download_part);
                return Err(e.into());
            }
        }
    };

    let err_text = stderr_handle.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&download_part);
        return Err(ToolDownloadError::Cancelled);
    }
    if !status.success() {
        let _ = fs::remove_file(&download_part);
        return Err(ToolDownloadError::DownloadFailed {
            tool: tool.display_name(),
            detail: if err_text.trim().is_empty() {
                format!("curl exited with status {:?}", status.code())
            } else {
                err_text.trim().to_string()
            },
        });
    }

    if tool.is_zip_archive() {
        on_progress(ToolDownloadProgress {
            tool,
            fraction: 0.94,
            downloaded_bytes: expected,
            approx_total_bytes: expected,
            stage: format!("Extracting {}…", tool.display_name()),
        });
        let extract_res = extract_single_file_from_zip(
            &download_part,
            tool.binary_name(),
            &staged_bin,
        );
        let _ = fs::remove_file(&download_part);
        extract_res.map_err(|detail| {
            let _ = fs::remove_file(&staged_bin);
            ToolDownloadError::ExtractFailed {
                tool: tool.display_name(),
                detail,
            }
        })?;
    } else if let Err(e) = fs::rename(&download_part, &staged_bin) {
        let _ = fs::remove_file(&download_part);
        let _ = fs::remove_file(&staged_bin);
        return Err(e.into());
    }

    // Verify binary size and ELF/Mach-O architecture compatibility before installing.
    let size_bytes = fs::metadata(&staged_bin).map(|m| m.len()).unwrap_or(0);
    if size_bytes < 512 * 1024 {
        let _ = fs::remove_file(&staged_bin);
        return Err(ToolDownloadError::VerificationFailed {
            tool: tool.display_name(),
            detail: format!("Downloaded binary is unexpectedly small ({size_bytes} bytes)."),
        });
    }

    let mut header = vec![0u8; 4096];
    let n = match File::open(&staged_bin).and_then(|mut f| f.read(&mut header)) {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_file(&staged_bin);
            return Err(e.into());
        }
    };
    header.truncate(n);
    let (arch, compatible) = inspect_binary_architecture(&header);
    if !compatible {
        let _ = fs::remove_file(&staged_bin);
        return Err(ToolDownloadError::VerificationFailed {
            tool: tool.display_name(),
            detail: format!(
                "Architecture `{arch}` is incompatible with host `{}`.",
                std::env::consts::ARCH
            ),
        });
    }

    if let Err(e) = set_executable_permissions(&staged_bin) {
        let _ = fs::remove_file(&staged_bin);
        return Err(e.into());
    }

    on_progress(ToolDownloadProgress {
        tool,
        fraction: 0.97,
        downloaded_bytes: size_bytes,
        approx_total_bytes: size_bytes,
        stage: format!("Verifying {}…", tool.display_name()),
    });

    let Some(version) = probe_tool_version(&staged_bin, "--version") else {
        let _ = fs::remove_file(&staged_bin);
        return Err(ToolDownloadError::VerificationFailed {
            tool: tool.display_name(),
            detail: "Downloaded binary failed `--version` self-check; keeping existing binary."
                .into(),
        });
    };
    if let Err(e) = fs::rename(&staged_bin, &dest) {
        let _ = fs::remove_file(&staged_bin);
        return Err(e.into());
    }

    on_progress(ToolDownloadProgress {
        tool,
        fraction: 1.0,
        downloaded_bytes: size_bytes,
        approx_total_bytes: size_bytes,
        stage: format!("{} ready", tool.display_name()),
    });

    Ok(ManagedToolInstallResult {
        tool,
        path: dest,
        version: Some(version),
        size_bytes,
    })
}

/// Ensures `yt-dlp` (required) and `deno` (JS runtime for YouTube extraction) are installed.
/// When `force_update` is `false`, skips tools already present in `binaries`.
pub fn ensure_ytdlp_and_deno<F>(
    binaries: &MediaBinaries,
    force_update: bool,
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<(PathBuf, Option<PathBuf>), ToolDownloadError>
where
    F: FnMut(ToolDownloadProgress),
{
    let ytdlp_path = if force_update || binaries.yt_dlp.is_none() {
        download_managed_tool(ManagedTool::YtDlp, cancel.clone(), &mut on_progress)?.path
    } else {
        binaries.yt_dlp.clone().expect("checked is_some")
    };

    let deno_path = if force_update || binaries.deno.is_none() {
        match download_managed_tool(ManagedTool::Deno, cancel, &mut on_progress) {
            Ok(res) => Some(res.path),
            Err(ToolDownloadError::Cancelled) => return Err(ToolDownloadError::Cancelled),
            Err(_) if !force_update => binaries.deno.clone(),
            Err(e) => return Err(e),
        }
    } else {
        binaries.deno.clone()
    };

    Ok((ytdlp_path, deno_path))
}

/// Removes an auto-downloaded binary from [`managed_tools_dir`], returning `true` if a file was deleted.
pub fn remove_managed_tool(tool: ManagedTool) -> std::io::Result<bool> {
    let path = tool.managed_path();
    if path.is_file() {
        fs::remove_file(path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn set_executable_permissions(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Extracts a single named entry (`member`) from a `.zip` archive into `dest_path`, trying
/// `unzip`, `bsdtar`, and `python3` in order so it works in minimal Linux/AppImage/Flatpak/macOS environments.
pub(crate) fn extract_single_file_from_zip(
    zip_path: &Path,
    member: &str,
    dest_path: &Path,
) -> Result<(), String> {
    // 1. `unzip -p <zip> <member>`
    if let Ok(out) = Command::new("unzip")
        .arg("-p")
        .arg(zip_path)
        .arg(member)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        fs::write(dest_path, &out.stdout).map_err(|e| e.to_string())?;
        return Ok(());
    }

    // 2. `bsdtar -xOf <zip> <member>`
    if let Ok(out) = Command::new("bsdtar")
        .args(["-xOf"])
        .arg(zip_path)
        .arg(member)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && !out.stdout.is_empty()
    {
        fs::write(dest_path, &out.stdout).map_err(|e| e.to_string())?;
        return Ok(());
    }

    // 3. `python3` stdlib `zipfile`
    let py_script = "import sys, zipfile; z=zipfile.ZipFile(sys.argv[1]); open(sys.argv[3],'wb').write(z.read(sys.argv[2]))";
    if let Ok(out) = Command::new("python3")
        .args(["-c", py_script])
        .arg(zip_path)
        .arg(member)
        .arg(dest_path)
        .stdin(Stdio::null())
        .output()
        && out.status.success()
        && dest_path.is_file()
    {
        return Ok(());
    }

    Err(format!(
        "Could not extract `{member}` from {} (tried unzip, bsdtar, python3)",
        zip_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_official_download_urls_for_supported_targets() {
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "linux", "x86_64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux")
        );
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "linux", "aarch64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64")
        );
        assert_eq!(
            download_url_for(ManagedTool::YtDlp, "macos", "aarch64"),
            Some("https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "linux", "x86_64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "linux", "aarch64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-unknown-linux-gnu.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "macos", "aarch64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip")
        );
        assert_eq!(
            download_url_for(ManagedTool::Deno, "macos", "x86_64"),
            Some("https://github.com/denoland/deno/releases/latest/download/deno-x86_64-apple-darwin.zip")
        );
        assert_eq!(download_url_for(ManagedTool::Deno, "windows", "x86_64"), None);
    }

    #[test]
    fn extracts_member_from_zip_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("deno.zip");
        let dest = dir.path().join("deno");

        // Build a minimal valid zip archive using python3 (available on Linux/macOS dev hosts).
        let ok = Command::new("python3")
            .args([
                "-c",
                "import sys, zipfile; z=zipfile.ZipFile(sys.argv[1],'w'); z.writestr('deno', b'hello-deno-binary'); z.close()",
            ])
            .arg(&zip_path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }

        extract_single_file_from_zip(&zip_path, "deno", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"hello-deno-binary");
    }
}
