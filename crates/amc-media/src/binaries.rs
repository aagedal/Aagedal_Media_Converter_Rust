use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolves external media tool binaries (ffmpeg, ffprobe, mpv, yt-dlp) using:
/// 1. Explicit user setting override
/// 2. Explicit environment override (`AMC_FFMPEG_PATH`, `AMC_FFPROBE_PATH`, etc.)
/// 3. Sibling `bin/` directory next to the running executable (for future bundled releases)
/// 4. System `PATH`
#[derive(Debug, Clone)]
pub struct MediaBinaries {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub mpv: Option<PathBuf>,
    pub yt_dlp: Option<PathBuf>,
}

impl MediaBinaries {
    pub fn discover() -> Self {
        Self::discover_with_overrides(None, None, None)
    }

    pub fn discover_with_overrides(
        ffmpeg_override: Option<&Path>,
        ffprobe_override: Option<&Path>,
        ytdlp_override: Option<&Path>,
    ) -> Self {
        Self {
            ffmpeg: resolve_binary("ffmpeg", "AMC_FFMPEG_PATH", ffmpeg_override),
            ffprobe: resolve_binary("ffprobe", "AMC_FFPROBE_PATH", ffprobe_override),
            mpv: resolve_binary("mpv", "AMC_MPV_PATH", None),
            yt_dlp: resolve_binary("yt-dlp", "AMC_YTDLP_PATH", ytdlp_override),
        }
    }
}

pub fn probe_tool_version(binary: &Path, flag: &str) -> Option<String> {
    let out = Command::new(binary).arg(flag).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn resolve_binary(name: &str, env_var: &str, user_override: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = user_override
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }

    if let Ok(explicit) = std::env::var(env_var) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for candidate in [dir.join("bin").join(name), dir.join(name)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    which::which(name).ok()
}
