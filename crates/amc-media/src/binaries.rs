use std::path::PathBuf;

/// Resolves external media tool binaries (ffmpeg, ffprobe, mpv, yt-dlp) using:
/// 1. Explicit environment override (`AMC_FFMPEG_PATH`, `AMC_FFPROBE_PATH`, etc.)
/// 2. Sibling `bin/` directory next to the running executable (for future bundled releases)
/// 3. System `PATH`
#[derive(Debug, Clone)]
pub struct MediaBinaries {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub mpv: Option<PathBuf>,
    pub yt_dlp: Option<PathBuf>,
}

impl MediaBinaries {
    pub fn discover() -> Self {
        Self {
            ffmpeg: resolve_binary("ffmpeg", "AMC_FFMPEG_PATH"),
            ffprobe: resolve_binary("ffprobe", "AMC_FFPROBE_PATH"),
            mpv: resolve_binary("mpv", "AMC_MPV_PATH"),
            yt_dlp: resolve_binary("yt-dlp", "AMC_YTDLP_PATH"),
        }
    }
}

fn resolve_binary(name: &str, env_var: &str) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var(env_var) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent() {
            for candidate in [dir.join("bin").join(name), dir.join(name)] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

    which::which(name).ok()
}
