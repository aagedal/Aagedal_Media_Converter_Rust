use amc_core::AppSettings;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolves external media tool binaries (ffmpeg, ffprobe, mpv, bmxtools, yt-dlp, deno, whisper,
/// rclone, tesseract, mkvextract, avmenc/avmdec, ssimulacra2) using:
/// 1. Explicit user setting override
/// 2. Explicit environment override (`AMC_FFMPEG_PATH`, `AMC_BMXTRANSWRAP_PATH`, etc.)
/// 3. User-writable managed tools directory (`<data_local_dir>/bin`, for auto-downloaded `yt-dlp`/`deno`)
/// 4. Bundled directory next to the running executable (`bin/`, sibling, `../bin/`, `../Resources/bin/` —
///    covers Linux tarball, AppImage `usr/bin/`, Flatpak `/app/bin/`, and macOS `.app`)
/// 5. Local repo media-build dist dir when running from `target/{debug,release}`
/// 6. System `PATH`
#[derive(Debug, Clone, Default)]
pub struct MediaBinaries {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub mpv: Option<PathBuf>,
    pub raw2bmx: Option<PathBuf>,
    pub bmxtranswrap: Option<PathBuf>,
    pub mxf2raw: Option<PathBuf>,
    pub yt_dlp: Option<PathBuf>,
    pub yt_dlp_rs: Option<PathBuf>,
    pub deno: Option<PathBuf>,
    pub whisper: Option<PathBuf>,
    pub rclone: Option<PathBuf>,
    pub tesseract: Option<PathBuf>,
    pub mkvextract: Option<PathBuf>,
    pub avmenc: Option<PathBuf>,
    pub avmdec: Option<PathBuf>,
    pub ssimulacra2: Option<PathBuf>,
    pub silero_vad: Option<PathBuf>,
    pub mcp_server: Option<PathBuf>,
}

/// Returns the user-writable directory where auto-downloaded tools (`yt-dlp`, `deno`) are stored.
/// Works seamlessly even when the app itself runs from a read-only AppImage, Flatpak (`/app`),
/// or signed macOS `.app` bundle.
pub fn managed_tools_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("AMC_MANAGED_TOOLS_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        .map(|d| d.data_local_dir().join("bin"))
        .unwrap_or_else(|| std::env::temp_dir().join("amc-managed-bin"))
}

impl MediaBinaries {
    pub fn discover() -> Self {
        Self::discover_with_overrides(None, None, None)
    }

    pub fn discover_from_settings(settings: &AppSettings) -> Self {
        Self {
            ffmpeg: resolve_binary(
                "ffmpeg",
                "AMC_FFMPEG_PATH",
                settings.ffmpeg_path_override.as_deref(),
            ),
            ffprobe: resolve_binary(
                "ffprobe",
                "AMC_FFPROBE_PATH",
                settings.ffprobe_path_override.as_deref(),
            ),
            mpv: resolve_binary(
                "mpv",
                "AMC_MPV_PATH",
                settings.mpv_path_override.as_deref(),
            ),
            raw2bmx: resolve_binary(
                "raw2bmx",
                "AMC_RAW2BMX_PATH",
                settings.raw2bmx_path_override.as_deref(),
            ),
            bmxtranswrap: resolve_binary(
                "bmxtranswrap",
                "AMC_BMXTRANSWRAP_PATH",
                settings.bmxtranswrap_path_override.as_deref(),
            ),
            mxf2raw: resolve_binary(
                "mxf2raw",
                "AMC_MXF2RAW_PATH",
                settings.mxf2raw_path_override.as_deref(),
            ),
            yt_dlp: resolve_binary(
                "yt-dlp",
                "AMC_YTDLP_PATH",
                settings.ytdlp_path_override.as_deref(),
            ),
            yt_dlp_rs: resolve_binary(
                "yt-dlp-rs",
                "AMC_YTDLP_RS_PATH",
                settings.ytdlp_rs_path_override.as_deref(),
            ),
            deno: resolve_binary(
                "deno",
                "AMC_DENO_PATH",
                settings.deno_path_override.as_deref(),
            ),
            whisper: resolve_first_binary(
                &["whisper-cli", "whisper-cpp", "whisper"],
                "AMC_WHISPER_PATH",
                settings.whisper_path_override.as_deref(),
            ),
            rclone: resolve_binary(
                "rclone",
                "AMC_RCLONE_PATH",
                settings.rclone_path_override.as_deref(),
            ),
            tesseract: resolve_binary(
                "tesseract",
                "AMC_TESSERACT_PATH",
                settings.tesseract_path_override.as_deref(),
            ),
            mkvextract: resolve_binary("mkvextract", "AMC_MKVEXTRACT_PATH", None),
            avmenc: resolve_binary(
                "avmenc",
                "AMC_AVMENC_PATH",
                settings.avmenc_path_override.as_deref(),
            ),
            avmdec: resolve_binary(
                "avmdec",
                "AMC_AVMDEC_PATH",
                settings.avmdec_path_override.as_deref(),
            ),
            ssimulacra2: resolve_first_binary(
                &["ssimulacra2_rs", "ssimulacra2"],
                "AMC_SSIMULACRA2_PATH",
                settings.ssimulacra2_path_override.as_deref(),
            ),
            silero_vad: resolve_silero_vad_model(settings.silero_vad_model_override.as_deref()),
            mcp_server: resolve_mcp_server_binary(),
        }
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
            raw2bmx: resolve_binary("raw2bmx", "AMC_RAW2BMX_PATH", None),
            bmxtranswrap: resolve_binary("bmxtranswrap", "AMC_BMXTRANSWRAP_PATH", None),
            mxf2raw: resolve_binary("mxf2raw", "AMC_MXF2RAW_PATH", None),
            yt_dlp: resolve_binary("yt-dlp", "AMC_YTDLP_PATH", ytdlp_override),
            yt_dlp_rs: resolve_binary("yt-dlp-rs", "AMC_YTDLP_RS_PATH", None),
            deno: resolve_binary("deno", "AMC_DENO_PATH", None),
            whisper: resolve_first_binary(
                &["whisper-cli", "whisper-cpp", "whisper"],
                "AMC_WHISPER_PATH",
                None,
            ),
            rclone: resolve_binary("rclone", "AMC_RCLONE_PATH", None),
            tesseract: resolve_binary("tesseract", "AMC_TESSERACT_PATH", None),
            mkvextract: resolve_binary("mkvextract", "AMC_MKVEXTRACT_PATH", None),
            avmenc: resolve_binary("avmenc", "AMC_AVMENC_PATH", None),
            avmdec: resolve_binary("avmdec", "AMC_AVMDEC_PATH", None),
            ssimulacra2: resolve_first_binary(
                &["ssimulacra2_rs", "ssimulacra2"],
                "AMC_SSIMULACRA2_PATH",
                None,
            ),
            silero_vad: resolve_silero_vad_model(None),
            mcp_server: resolve_mcp_server_binary(),
        }
    }

    pub fn has_bmxtools(&self) -> bool {
        self.raw2bmx.is_some() || self.bmxtranswrap.is_some() || self.mxf2raw.is_some()
    }
}

pub fn probe_tool_version(binary: &Path, flag: &str) -> Option<String> {
    let out = Command::new(binary)
        .arg(flag)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = stdout
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())
    {
        return Some(line.to_string());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn resolve_first_binary(
    names: &[&str],
    env_var: &str,
    user_override: Option<&Path>,
) -> Option<PathBuf> {
    for (idx, name) in names.iter().enumerate() {
        let ov = if idx == 0 { user_override } else { None };
        if let Some(found) = resolve_binary(name, env_var, ov) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn current_exe_resolved() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

pub(crate) fn dev_media_build_dist_dir(exe: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let arch = std::env::consts::ARCH;
        for ancestor in exe.ancestors() {
            let candidate = ancestor
                .join("packaging")
                .join("linux")
                .join("media-build")
                .join("dist")
                .join(arch);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        for ancestor in exe.ancestors() {
            let candidate = ancestor.join("packaging").join("macos").join("dist");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = exe;
        None
    }
}

/// Resolves a binary by checking `AMC_*` env override, managed dir, bundled dirs (including
/// AppImage/Flatpak/macOS `.app`), dev dist dir, and `PATH`.
pub fn resolve_bundled_or_system_binary(name: &str, env_var: &str) -> Option<PathBuf> {
    resolve_binary(name, env_var, None)
}

/// Resolves a companion binary (such as `raw2bmx` alongside `ffmpeg` or `mxf2raw` alongside
/// `bmxtranswrap`), honoring `env_var` first, then `preferred_dir`, then bundled/managed/`PATH`.
pub fn resolve_tool_alongside(
    preferred_dir: Option<&Path>,
    name: &str,
    env_var: &str,
) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var(env_var) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    let bin_file = binary_filename(name);
    if let Some(dir) = preferred_dir {
        let sibling = dir.join(&bin_file);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    resolve_binary(name, env_var, None)
}

fn binary_filename(name: &str) -> String {
    if !std::env::consts::EXE_SUFFIX.is_empty() && !name.ends_with(std::env::consts::EXE_SUFFIX) {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    } else {
        name.to_string()
    }
}

/// Resolves the bundled or user-configured Silero VAD GGML model (`ggml-silero-v6.2.0.bin`).
pub fn resolve_silero_vad_model(user_override: Option<&Path>) -> Option<PathBuf> {
    const NAMES: &[&str] = &[
        "ggml-silero-v6.2.0.bin",
        "ggml-silero-v5.1.2.bin",
        "silero-vad.bin",
    ];

    if let Some(p) = user_override
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }

    if let Ok(explicit) = std::env::var("AMC_SILERO_VAD_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(exe) = current_exe_resolved() {
        if let Some(dir) = exe.parent() {
            for base in [
                dir.join("models"),
                dir.join("..").join("models"),
                dir.join("..")
                    .join("share")
                    .join("aagedal-media-converter")
                    .join("models"),
                dir.join("..").join("Resources").join("models"),
            ] {
                for name in NAMES {
                    let cand = base.join(name);
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
        if let Some(dist) = dev_media_build_dist_dir(&exe) {
            let models = dist.join("models");
            for name in NAMES {
                let cand = models.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }

    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        for base in [
            home.join(".local/share/whisper"),
            home.join(".cache/whisper"),
            home.join("Models"),
        ] {
            for name in NAMES {
                let cand = base.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }

    None
}

/// Resolves the companion `aagedal-media-converter-mcp` stdio server binary via
/// `AMC_MCP_PATH`, sibling to the current executable, workspace `target/{release,debug}`, or `PATH`.
pub fn resolve_mcp_server_binary() -> Option<PathBuf> {
    const BIN_NAME: &str = "aagedal-media-converter-mcp";
    let bin_file = format!("{BIN_NAME}{}", std::env::consts::EXE_SUFFIX);
    if let Some(found) = resolve_binary(BIN_NAME, "AMC_MCP_PATH", None) {
        return Some(found);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let direct = dir.join(&bin_file);
            if direct.is_file() {
                return Some(direct);
            }
        }
        for ancestor in exe.ancestors() {
            for profile in ["release", "debug"] {
                let cand = ancestor.join("target").join(profile).join(&bin_file);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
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

    let bin_file = binary_filename(name);

    // Check user-writable managed tools directory (auto-downloaded `yt-dlp`, `deno`, etc.)
    // before bundled or system PATH so in-app updates always take effect in AppImage/Flatpak.
    let managed = managed_tools_dir().join(&bin_file);
    if managed.is_file() {
        return Some(managed);
    }

    if let Some(bundled) = bundled_binary_path(name) {
        return Some(bundled);
    }

    which::which(name).ok()
}

/// The copy of `name` shipped with the app (AppImage/Flatpak/`.app` bundle, or the dev
/// media-build output), skipping managed downloads, overrides and `PATH`.
pub fn bundled_binary_path(name: &str) -> Option<PathBuf> {
    let bin_file = binary_filename(name);
    let exe = current_exe_resolved()?;
    if let Some(dir) = exe.parent() {
        for candidate in [
            dir.join("bin").join(&bin_file),
            dir.join(&bin_file),
            dir.join("..").join("bin").join(&bin_file),
            dir.join("..").join("Resources").join("bin").join(&bin_file),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let candidate = dev_media_build_dist_dir(&exe)?.join("bin").join(&bin_file);
    candidate.is_file().then_some(candidate)
}

/// Probed FFmpeg encoder & filter capabilities for `Tools & Diagnostics` and MCP `check_binaries`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FfmpegCapabilities {
    pub libx264: bool,
    pub libx265: bool,
    pub libsvtav1: bool,
    pub libvpx_vp9: bool,
    pub prores_ks: bool,
    pub h264_nvenc: bool,
    pub hevc_nvenc: bool,
    pub h264_vaapi: bool,
    pub hevc_vaapi: bool,
    pub h264_videotoolbox: bool,
    pub hevc_videotoolbox: bool,
    pub libvmaf: bool,
    pub xpsnr_filter: bool,
    pub whisper_filter: bool,
    pub loudnorm_filter: bool,
}

/// Probes available encoders and key filters from `ffmpeg -encoders` and `ffmpeg -filters`.
pub fn probe_ffmpeg_capabilities(ffmpeg_path: &Path) -> FfmpegCapabilities {
    let mut caps = FfmpegCapabilities::default();

    if let Ok(out) = std::process::Command::new(ffmpeg_path)
        .args(["-hide_banner", "-encoders"])
        .stdin(std::process::Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let has_enc = |name: &str| {
            text.lines().any(|line| {
                line.split_whitespace()
                    .nth(1)
                    .is_some_and(|tok| tok == name)
            })
        };
        caps.libx264 = has_enc("libx264");
        caps.libx265 = has_enc("libx265");
        caps.libsvtav1 = has_enc("libsvtav1");
        caps.libvpx_vp9 = has_enc("libvpx-vp9");
        caps.prores_ks = has_enc("prores_ks");
        caps.h264_nvenc = has_enc("h264_nvenc");
        caps.hevc_nvenc = has_enc("hevc_nvenc");
        caps.h264_vaapi = has_enc("h264_vaapi");
        caps.hevc_vaapi = has_enc("hevc_vaapi");
        caps.h264_videotoolbox = has_enc("h264_videotoolbox");
        caps.hevc_videotoolbox = has_enc("hevc_videotoolbox");
    }

    if let Ok(out) = std::process::Command::new(ffmpeg_path)
        .args(["-hide_banner", "-filters"])
        .stdin(std::process::Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let has_flt = |name: &str| {
            text.lines().any(|line| {
                line.split_whitespace()
                    .nth(1)
                    .is_some_and(|tok| tok == name)
            })
        };
        caps.libvmaf = has_flt("libvmaf");
        caps.xpsnr_filter = has_flt("xpsnr");
        caps.whisper_filter = has_flt("whisper");
        caps.loudnorm_filter = has_flt("loudnorm");
    }

    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_companion_tool_from_preferred_sibling_directory() {
        let dir = tempfile::tempdir().unwrap();
        let fake_raw2bmx = dir.path().join(binary_filename("raw2bmx"));
        std::fs::write(&fake_raw2bmx, b"#!/bin/sh\n").unwrap();

        let resolved =
            resolve_tool_alongside(Some(dir.path()), "raw2bmx", "AMC_TEST_UNSET_RAW2BMX_PATH");
        assert_eq!(resolved, Some(fake_raw2bmx));
    }

    #[test]
    fn managed_tools_dir_returns_bin_subdir() {
        let dir = managed_tools_dir();
        assert!(!dir.as_os_str().is_empty());
    }
}
