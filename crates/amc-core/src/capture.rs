use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Screen recording codec & container preset (mirrors Swift's `CapturePreset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CapturePreset {
    /// Fragmented `.mov` HEVC 10-bit CFR — edit while recording in DaVinci Resolve / Premiere.
    #[default]
    HevcGrowing,
    /// Fragmented `.mov` H.264 CFR — maximum compatibility, edit while recording.
    AvcGrowing,
    /// Visually lossless ProRes 4444 / high-bitrate intra `.mov`.
    ProRes4444,
    /// Compact hardware HEVC 10-bit VFR (best for importing after recording).
    Hevc10BitVfr,
    /// Hardware AV1 10-bit (compact high-efficiency archival/web capture).
    Av110Bit,
}

impl CapturePreset {
    pub const ALL: &'static [Self] = &[
        Self::HevcGrowing,
        Self::AvcGrowing,
        Self::ProRes4444,
        Self::Hevc10BitVfr,
        Self::Av110Bit,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::HevcGrowing => "Growing HEVC 10-bit (Resolve/Premiere)",
            Self::AvcGrowing => "Growing H.264 (Compatibility)",
            Self::ProRes4444 => "ProRes 4444 (Visually Lossless)",
            Self::Hevc10BitVfr => "HEVC 10-bit (VFR Compact)",
            Self::Av110Bit => "AV1 10-bit (High Efficiency)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::HevcGrowing => "Growing HEVC",
            Self::AvcGrowing => "Growing H.264",
            Self::ProRes4444 => "ProRes 4444",
            Self::Hevc10BitVfr => "HEVC VFR",
            Self::Av110Bit => "AV1 10-bit",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::HevcGrowing => {
                "Constant frame rate (CFR) fragmented .mov — can be imported & edited in DaVinci Resolve / Premiere while still recording."
            }
            Self::AvcGrowing => {
                "Constant frame rate (CFR) fragmented H.264 .mov for maximum compatibility and edit-while-recording."
            }
            Self::ProRes4444 => {
                "Visually lossless mastering capture (ProRes 4444 on FFmpeg/macOS, ultra-quality HEVC 10-bit on gpu-screen-recorder)."
            }
            Self::Hevc10BitVfr => {
                "Variable frame rate (VFR) HEVC 10-bit — smaller files on static screens; best for importing after recording."
            }
            Self::Av110Bit => {
                "Hardware AV1 10-bit in MKV/MP4 for ultra-compact crisp screen recordings."
            }
        }
    }

    pub fn is_growing(self) -> bool {
        matches!(self, Self::HevcGrowing | Self::AvcGrowing)
    }

    pub fn is_cfr(self) -> bool {
        matches!(self, Self::HevcGrowing | Self::AvcGrowing | Self::ProRes4444)
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::HevcGrowing | Self::AvcGrowing | Self::ProRes4444 | Self::Hevc10BitVfr => "mov",
            Self::Av110Bit => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaptureFrameRate {
    #[default]
    Auto,
    Fps24,
    Fps25,
    Fps30,
    Fps50,
    Fps60,
    Fps120,
}

impl CaptureFrameRate {
    pub const ALL: &'static [Self] = &[
        Self::Auto,
        Self::Fps24,
        Self::Fps25,
        Self::Fps30,
        Self::Fps50,
        Self::Fps60,
        Self::Fps120,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Fps24 => "24 fps",
            Self::Fps25 => "25 fps",
            Self::Fps30 => "30 fps",
            Self::Fps50 => "50 fps",
            Self::Fps60 => "60 fps",
            Self::Fps120 => "120 fps",
        }
    }

    pub fn resolve_fps(self, monitor_refresh: Option<f64>) -> u32 {
        match self {
            Self::Auto => monitor_refresh
                .filter(|r| r.is_finite() && *r >= 15.0)
                .map(|r| r.round().clamp(24.0, 120.0) as u32)
                .unwrap_or(60),
            Self::Fps24 => 24,
            Self::Fps25 => 25,
            Self::Fps30 => 30,
            Self::Fps50 => 50,
            Self::Fps60 => 60,
            Self::Fps120 => 120,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaptureQuality {
    Medium,
    High,
    #[default]
    VeryHigh,
    Ultra,
}

impl CaptureQuality {
    pub const ALL: &'static [Self] = &[Self::Medium, Self::High, Self::VeryHigh, Self::Ultra];

    pub fn label(self) -> &'static str {
        match self {
            Self::Medium => "Medium",
            Self::High => "High",
            Self::VeryHigh => "Very High",
            Self::Ultra => "Ultra",
        }
    }

    pub fn gsr_flag(self) -> &'static str {
        match self {
            Self::Medium => "medium",
            Self::High => "high",
            Self::VeryHigh => "very_high",
            Self::Ultra => "ultra",
        }
    }

    pub fn crf(self) -> u8 {
        match self {
            Self::Medium => 24,
            Self::High => 20,
            Self::VeryHigh => 17,
            Self::Ultra => 14,
        }
    }

    /// Quality value (`1..=100`) for macOS VideoToolbox `-q:v`.
    pub fn videotoolbox_q(self) -> u8 {
        match self {
            Self::Medium => 55,
            Self::High => 68,
            Self::VeryHigh => 80,
            Self::Ultra => 92,
        }
    }
}

/// Color space / HDR mode for screen recording (Swift `CaptureColorSpace` parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaptureColorSpace {
    #[default]
    SdrRec709,
    HdrPqRec2020,
    HdrHlgRec2020,
}

impl CaptureColorSpace {
    pub const ALL: &'static [Self] = &[
        Self::SdrRec709,
        Self::HdrPqRec2020,
        Self::HdrHlgRec2020,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SdrRec709 => "SDR (Rec.709)",
            Self::HdrPqRec2020 => "HDR10 PQ (Rec.2020)",
            Self::HdrHlgRec2020 => "HDR HLG (Rec.2020)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::SdrRec709 => "SDR",
            Self::HdrPqRec2020 => "HDR10 PQ",
            Self::HdrHlgRec2020 => "HDR HLG",
        }
    }

    pub fn is_hdr(self) -> bool {
        !matches!(self, Self::SdrRec709)
    }
}

/// Audio codec for screen capture (AAC compressed vs uncompressed 24-bit PCM / lossless).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaptureAudioCodec {
    #[default]
    Aac,
    Pcm24,
}

impl CaptureAudioCodec {
    pub const ALL: &'static [Self] = &[Self::Aac, Self::Pcm24];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aac => "AAC 192k",
            Self::Pcm24 => "PCM 24-bit (Lossless)",
        }
    }
}

/// Recording backend available on the current OS/display server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureBackend {
    GpuScreenRecorder,
    WlScreenrec,
    WfRecorder,
    FfmpegX11Grab,
    FfmpegAvFoundation,
}

impl CaptureBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::GpuScreenRecorder => "GPU Screen Recorder (Wayland/X11)",
            Self::WlScreenrec => "wl-screenrec (Wayland)",
            Self::WfRecorder => "wf-recorder (Wayland)",
            Self::FfmpegX11Grab => "FFmpeg x11grab (X11)",
            Self::FfmpegAvFoundation => "FFmpeg AVFoundation (macOS)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureDisplay {
    /// Backend identifier (e.g. `DP-1`, `HDMI-A-1`, `focused`, `portal`, or macOS screen index `"0"`).
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub refresh_hz: Option<f64>,
    pub is_primary: bool,
    #[serde(default)]
    pub supports_hdr: bool,
}

impl CaptureDisplay {
    pub fn summary(&self) -> String {
        let mut s = self.name.clone();
        if self.width > 0 && self.height > 0 {
            s.push_str(&format!(" ({}×{}", self.width, self.height));
            if let Some(hz) = self.refresh_hz {
                s.push_str(&format!(" @ {:.0}Hz", hz));
            }
            if self.supports_hdr {
                s.push_str(" HDR");
            }
            s.push(')');
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureAudioDevice {
    pub id: String,
    pub label: String,
    pub is_monitor: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl CaptureRegion {
    pub fn is_valid(&self) -> bool {
        self.width >= 16 && self.height >= 16
    }

    /// Even-aligned dimensions for YUV420/422 video encoders.
    pub fn normalized(&self) -> Self {
        Self {
            x: self.x.max(0),
            y: self.y.max(0),
            width: ((self.width / 2).max(8)) * 2,
            height: ((self.height / 2).max(8)) * 2,
        }
    }

    /// `WxH+X+Y` format used by `gpu-screen-recorder -region`.
    pub fn gsr_geometry(&self) -> String {
        let n = self.normalized();
        format!("{}x{}+{}+{}", n.width, n.height, n.x, n.y)
    }

    /// `X,Y WxH` format used by `slurp`, `grim`, `wf-recorder`, and `wl-screenrec`.
    pub fn wl_geometry(&self) -> String {
        let n = self.normalized();
        format!("{},{} {}x{}", n.x, n.y, n.width, n.height)
    }

    pub fn display(&self) -> String {
        format!("{}×{} at ({}, {})", self.width, self.height, self.x, self.y)
    }

    /// The largest region with `lock`'s aspect ratio inside this one, centred in it, with
    /// even dimensions. Unchanged for [`CaptureAspectLock::Free`].
    pub fn fitted_to_aspect(&self, lock: CaptureAspectLock) -> Self {
        let Some((rw, rh)) = lock.ratio() else {
            return *self;
        };
        let (w, h) = (u64::from(self.width), u64::from(self.height));
        let (rw, rh) = (u64::from(rw), u64::from(rh));
        let (fit_w, fit_h) = if w * rh > h * rw {
            (h * rw / rh, h)
        } else {
            (w, w * rh / rw)
        };
        let fit_w = (fit_w as u32 & !1).max(16);
        let fit_h = (fit_h as u32 & !1).max(16);
        Self {
            x: self.x + (self.width.saturating_sub(fit_w) / 2) as i32,
            y: self.y + (self.height.saturating_sub(fit_h) / 2) as i32,
            width: fit_w,
            height: fit_h,
        }
    }
}

/// Aspect ratio the capture region is locked to (Swift region overlay aspect-ratio menu).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureAspectLock {
    #[default]
    Free,
    Ratio16x9,
    Ratio9x16,
    Ratio1x1,
    Ratio3x2,
    Ratio2x3,
    Ratio4x3,
    Ratio3x4,
}

impl CaptureAspectLock {
    pub const ALL: [Self; 8] = [
        Self::Free,
        Self::Ratio16x9,
        Self::Ratio9x16,
        Self::Ratio1x1,
        Self::Ratio3x2,
        Self::Ratio2x3,
        Self::Ratio4x3,
        Self::Ratio3x4,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Ratio16x9 => "16:9",
            Self::Ratio9x16 => "9:16",
            Self::Ratio1x1 => "1:1",
            Self::Ratio3x2 => "3:2",
            Self::Ratio2x3 => "2:3",
            Self::Ratio4x3 => "4:3",
            Self::Ratio3x4 => "3:4",
        }
    }

    /// Width and height parts of the ratio; `None` when free.
    pub fn ratio(self) -> Option<(u32, u32)> {
        match self {
            Self::Free => None,
            Self::Ratio16x9 => Some((16, 9)),
            Self::Ratio9x16 => Some((9, 16)),
            Self::Ratio1x1 => Some((1, 1)),
            Self::Ratio3x2 => Some((3, 2)),
            Self::Ratio2x3 => Some((2, 3)),
            Self::Ratio4x3 => Some((4, 3)),
            Self::Ratio3x4 => Some((3, 4)),
        }
    }
}

/// GPU Screen Recorder's audio source for every application except `apps`
/// (`app-inverse:a|app-inverse:b`), or `None` when nothing is excluded.
pub fn gsr_app_inverse_source(apps: &[String]) -> Option<String> {
    let sources: Vec<String> = apps
        .iter()
        .map(|app| app.trim())
        .filter(|app| !app.is_empty())
        .map(|app| format!("app-inverse:{}", app.replace('|', "")))
        .collect();
    (!sources.is_empty()).then(|| sources.join("|"))
}

/// Persisted Screen Capture configuration inside `AppSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureSettings {
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
    #[serde(default)]
    pub preset: CapturePreset,
    #[serde(default)]
    pub frame_rate: CaptureFrameRate,
    #[serde(default)]
    pub quality: CaptureQuality,
    #[serde(default)]
    pub color_space: CaptureColorSpace,
    #[serde(default)]
    pub audio_codec: CaptureAudioCodec,
    #[serde(default = "crate::default_true")]
    pub include_system_audio: bool,
    #[serde(default)]
    pub system_audio_device_id: Option<String>,
    #[serde(default)]
    pub include_microphone: bool,
    #[serde(default)]
    pub microphone_device_id: Option<String>,
    /// Applications whose sound is left out of the system audio (Swift "Hide and Exclude
    /// Sound"). GPU Screen Recorder only: it then records every other app instead of the
    /// output device.
    #[serde(default)]
    pub excluded_audio_apps: Vec<String>,
    #[serde(default)]
    pub hide_cursor: bool,
    #[serde(default)]
    pub region_mode: bool,
    #[serde(default)]
    pub region: Option<CaptureRegion>,
    #[serde(default = "crate::default_true")]
    pub auto_enqueue: bool,
    #[serde(default)]
    pub auto_stop_seconds: Option<u64>,
    /// Aspect ratio the region is locked to while picking and applying it.
    #[serde(default)]
    pub region_aspect_lock: CaptureAspectLock,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            output_dir: None,
            preset: CapturePreset::default(),
            frame_rate: CaptureFrameRate::default(),
            quality: CaptureQuality::default(),
            color_space: CaptureColorSpace::default(),
            audio_codec: CaptureAudioCodec::default(),
            include_system_audio: true,
            system_audio_device_id: None,
            include_microphone: false,
            microphone_device_id: None,
            excluded_audio_apps: Vec::new(),
            hide_cursor: false,
            region_mode: false,
            region: None,
            auto_enqueue: true,
            auto_stop_seconds: None,
            region_aspect_lock: CaptureAspectLock::Free,
        }
    }
}

/// Full capture invocation request built from UI settings + selected display.
#[derive(Debug, Clone)]
pub struct CaptureRequest {
    pub backend: CaptureBackend,
    pub display: CaptureDisplay,
    pub settings: CaptureSettings,
    pub output_path: PathBuf,
    pub system_audio_source: Option<String>,
}

impl CaptureRequest {
    pub fn resolved_fps(&self) -> u32 {
        self.settings.frame_rate.resolve_fps(self.display.refresh_hz)
    }

    pub fn active_region(&self) -> Option<CaptureRegion> {
        self.settings
            .region_mode
            .then_some(self.settings.region)
            .flatten()
            .filter(|r| r.is_valid())
    }

    /// Returns human-readable capability warnings when the selected backend falls back
    /// from the chosen preset, HDR mode, or multi-track audio configuration.
    pub fn backend_warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.settings.include_system_audio
            && !self.settings.excluded_audio_apps.is_empty()
            && self.backend != CaptureBackend::GpuScreenRecorder
        {
            warnings.push(
                "Excluding app sound needs GPU Screen Recorder; this backend records all system audio."
                    .into(),
            );
        }
        match self.backend {
            CaptureBackend::GpuScreenRecorder => {
                if self.settings.preset == CapturePreset::ProRes4444 {
                    warnings.push(
                        "GPU Screen Recorder does not encode ProRes; falling back to Ultra HEVC 10-bit."
                            .into(),
                    );
                }
            }
            CaptureBackend::WlScreenrec => {
                if self.settings.preset == CapturePreset::ProRes4444
                    || self.settings.preset == CapturePreset::Av110Bit
                {
                    warnings.push(format!(
                        "wl-screenrec does not support {}; falling back to HEVC.",
                        self.settings.preset.short_label()
                    ));
                }
                if self.settings.include_system_audio && self.settings.include_microphone {
                    warnings.push(
                        "wl-screenrec captures only a single audio track; switch to GPU Screen Recorder for separate System + Mic tracks."
                            .into(),
                    );
                }
                if self.settings.color_space.is_hdr() {
                    warnings.push(
                        "wl-screenrec HDR metadata signaling is limited; GPU Screen Recorder is recommended for HDR."
                            .into(),
                    );
                }
            }
            CaptureBackend::WfRecorder => {
                if self.settings.preset == CapturePreset::Av110Bit {
                    warnings.push(
                        "wf-recorder AV1 preset falls back to HEVC (libx265).".into(),
                    );
                }
                if self.settings.include_system_audio && self.settings.include_microphone {
                    warnings.push(
                        "wf-recorder records a single audio source (System Audio takes priority over Microphone)."
                            .into(),
                    );
                }
                if self.settings.color_space.is_hdr() {
                    warnings.push(
                        "wf-recorder does not natively capture 10-bit HDR frames; output will be SDR."
                            .into(),
                    );
                }
            }
            CaptureBackend::FfmpegX11Grab => {
                if self.settings.color_space.is_hdr() {
                    warnings.push(
                        "X11 capture (x11grab) is SDR only; HDR PQ/HLG requires Wayland + gpu-screen-recorder."
                            .into(),
                    );
                }
            }
            CaptureBackend::FfmpegAvFoundation => {
                if self.settings.color_space.is_hdr() {
                    warnings.push(
                        "macOS FFmpeg AVFoundation capture is SDR only; HDR capture requires ScreenCaptureKit."
                            .into(),
                    );
                }
                if self.settings.include_system_audio
                    && self
                        .settings
                        .system_audio_device_id
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .or(self.system_audio_source.as_deref().filter(|s| !s.is_empty()))
                        .is_none()
                {
                    warnings.push(
                        "macOS system audio capture via FFmpeg requires a virtual loopback device (e.g. BlackHole or Loopback) selected as System Audio."
                            .into(),
                    );
                }
            }
        }
        if self.settings.color_space.is_hdr() && self.settings.preset == CapturePreset::AvcGrowing {
            warnings.push(
                "H.264 Growing is 8-bit SDR only; switch to HEVC 10-bit, ProRes 4444, or AV1 10-bit for HDR."
                    .into(),
            );
        }
        warnings
    }

    /// Builds CLI arguments for `gpu-screen-recorder`.
    pub fn build_gsr_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(region) = self.active_region() {
            args.extend([
                "-w".into(),
                "region".into(),
                "-region".into(),
                region.gsr_geometry(),
            ]);
        } else {
            let target = if self.display.id.is_empty() {
                "focused"
            } else {
                &self.display.id
            };
            args.extend(["-w".into(), target.to_string()]);
        }

        let container = self.settings.preset.file_extension();
        args.extend(["-c".into(), container.into()]);
        args.extend(["-f".into(), self.resolved_fps().to_string()]);

        let hdr = self.settings.color_space.is_hdr();
        let codec = match self.settings.preset {
            CapturePreset::HevcGrowing | CapturePreset::Hevc10BitVfr | CapturePreset::ProRes4444 => {
                if hdr { "hevc_hdr" } else { "hevc_10bit" }
            }
            CapturePreset::AvcGrowing => "h264",
            CapturePreset::Av110Bit => {
                if hdr { "av1_hdr" } else { "av1_10bit" }
            }
        };
        args.extend(["-k".into(), codec.into()]);

        let quality = if self.settings.preset == CapturePreset::ProRes4444 {
            "ultra"
        } else {
            self.settings.quality.gsr_flag()
        };
        args.extend(["-q".into(), quality.into()]);

        let fm = if self.settings.preset.is_cfr() {
            "cfr"
        } else {
            "vfr"
        };
        args.extend(["-fm".into(), fm.into()]);

        args.extend([
            "-cursor".into(),
            if self.settings.hide_cursor {
                "no".into()
            } else {
                "yes".into()
            },
        ]);

        // Audio tracks: system audio + optional microphone (separate tracks in container)
        let mut has_gsr_audio = false;
        if self.settings.include_system_audio {
            let sys = match gsr_app_inverse_source(&self.settings.excluded_audio_apps) {
                Some(every_other_app) => every_other_app,
                None => self
                    .settings
                    .system_audio_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(self.system_audio_source.as_deref().filter(|s| !s.is_empty()))
                    .unwrap_or("default_output")
                    .to_string(),
            };
            args.extend(["-a".into(), sys]);
            has_gsr_audio = true;
        }
        if self.settings.include_microphone {
            let mic = self
                .settings
                .microphone_device_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("default_input");
            args.extend(["-a".into(), mic.to_string()]);
            has_gsr_audio = true;
        }
        if has_gsr_audio && self.settings.audio_codec == CaptureAudioCodec::Pcm24 {
            args.extend(["-ac".into(), "flac".into()]);
        }

        if self.settings.preset.is_growing() {
            args.extend([
                "-ffmpeg-opts".into(),
                "movflags=+frag_keyframe+empty_moov+default_base_moof".into(),
            ]);
        }

        args.extend(["-fallback-cpu-encoding".into(), "yes".into()]);
        args.extend(["-o".into(), self.output_path.to_string_lossy().into_owned()]);
        args
    }

    /// Builds CLI arguments for `wl-screenrec`.
    pub fn build_wl_screenrec_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(region) = self.active_region() {
            args.extend(["-g".into(), region.wl_geometry()]);
        } else if !self.display.id.is_empty()
            && self.display.id != "focused"
            && self.display.id != "portal"
        {
            args.extend(["-o".into(), self.display.id.clone()]);
        }
        let codec = match self.settings.preset {
            CapturePreset::AvcGrowing => "avc",
            _ => "hevc",
        };
        args.extend(["--codec".into(), codec.into()]);
        args.extend(["--max-fps".into(), self.resolved_fps().to_string()]);
        if self.settings.hide_cursor {
            args.push("--no-cursor".into());
        }
        if self.settings.include_system_audio || self.settings.include_microphone {
            args.push("--audio".into());
            let selected_audio = if self.settings.include_system_audio {
                self.settings
                    .system_audio_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(self.system_audio_source.as_deref().filter(|s| !s.is_empty()))
                    .or(self.settings.microphone_device_id.as_deref().filter(|s| !s.is_empty()))
            } else {
                self.settings
                    .microphone_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
            };
            if let Some(dev) = selected_audio {
                args.extend(["--audio-device".into(), dev.to_string()]);
            }
        }
        args.extend(["-f".into(), self.output_path.to_string_lossy().into_owned()]);
        args
    }

    /// Builds CLI arguments for `wf-recorder`.
    pub fn build_wf_recorder_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(region) = self.active_region() {
            args.extend(["-g".into(), region.wl_geometry()]);
        } else if !self.display.id.is_empty()
            && self.display.id != "focused"
            && self.display.id != "portal"
        {
            args.extend(["-o".into(), self.display.id.clone()]);
        }
        args.extend(["-r".into(), self.resolved_fps().to_string()]);
        let codec = match self.settings.preset {
            CapturePreset::AvcGrowing => "libx264",
            CapturePreset::ProRes4444 => "prores_ks",
            _ => "libx265",
        };
        args.extend(["-c".into(), codec.into()]);
        if self.settings.include_system_audio || self.settings.include_microphone {
            let selected_audio = if self.settings.include_system_audio {
                self.settings
                    .system_audio_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(self.system_audio_source.as_deref().filter(|s| !s.is_empty()))
            } else {
                self.settings
                    .microphone_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
            };
            if let Some(dev) = selected_audio {
                args.push(format!("--audio={dev}"));
            } else {
                args.push("--audio".into());
            }
        }
        if self.settings.preset.is_growing() {
            // Note: `wf-recorder -p` sets encoder codec options (not muxer flags). Use `-m` for
            // muxer format when targeting fragmented/growing MP4 output.
            let ext = self
                .output_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "mp4" || ext == "mov" {
                args.extend(["-m".into(), "mp4".into()]);
            }
        }
        args.extend(["-f".into(), self.output_path.to_string_lossy().into_owned()]);
        args
    }

    /// Builds FFmpeg `x11grab` (+ PulseAudio) arguments for Linux X11 sessions.
    pub fn build_x11grab_args(&self, x11_display: &str) -> Vec<String> {
        let fps = self.resolved_fps();
        let (x, y, w, h) = if let Some(r) = self.active_region() {
            let n = r.normalized();
            (n.x, n.y, n.width, n.height)
        } else {
            let w = (self.display.width / 2).max(320) * 2;
            let h = (self.display.height / 2).max(240) * 2;
            (self.display.x.max(0), self.display.y.max(0), w, h)
        };

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-f".into(),
            "x11grab".into(),
            "-framerate".into(),
            fps.to_string(),
            "-draw_mouse".into(),
            if self.settings.hide_cursor { "0" } else { "1" }.into(),
            "-video_size".into(),
            format!("{w}x{h}"),
            "-i".into(),
            format!("{x11_display}+{x},{y}"),
        ];

        let mut audio_inputs = 0usize;
        if self.settings.include_system_audio {
            let src = self
                .settings
                .system_audio_device_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(self.system_audio_source.as_deref())
                .unwrap_or("default");
            args.extend(["-f".into(), "pulse".into(), "-i".into(), src.to_string()]);
            audio_inputs += 1;
        }
        if self.settings.include_microphone {
            let src = self
                .settings
                .microphone_device_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("default");
            args.extend(["-f".into(), "pulse".into(), "-i".into(), src.to_string()]);
            audio_inputs += 1;
        }
        if audio_inputs >= 2 {
            // Preserve video + both system audio and microphone as separate audio tracks.
            args.extend([
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "1:a:0".into(),
                "-map".into(),
                "2:a:0".into(),
            ]);
        }

        self.append_ffmpeg_output_codec_args(&mut args, audio_inputs > 0, false);
        args
    }

    /// Builds FFmpeg `avfoundation` arguments for macOS screen capture.
    /// Supports separate system-audio (loopback device) and microphone tracks when both are configured.
    pub fn build_avfoundation_args(&self) -> Vec<String> {
        let fps = self.resolved_fps();
        let screen_idx = if self.display.id.is_empty() || self.display.id == "focused" {
            "Capture screen 0"
        } else {
            &self.display.id
        };
        let sys_audio = if self.settings.include_system_audio {
            self.settings
                .system_audio_device_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(self.system_audio_source.as_deref().filter(|s| !s.is_empty()))
        } else {
            None
        };
        let mic_audio = if self.settings.include_microphone {
            Some(
                self.settings
                    .microphone_device_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("0"),
            )
        } else {
            None
        };
        let primary_audio = sys_audio.or(mic_audio).unwrap_or("none");
        let secondary_mic = if sys_audio.is_some() && mic_audio.is_some() && sys_audio != mic_audio {
            mic_audio
        } else {
            None
        };
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-y".into(),
            "-nostdin".into(),
            "-f".into(),
            "avfoundation".into(),
            "-framerate".into(),
            fps.to_string(),
            "-capture_cursor".into(),
            if self.settings.hide_cursor { "0" } else { "1" }.into(),
            "-i".into(),
            format!("{screen_idx}:{primary_audio}"),
        ];
        if let Some(mic_idx) = secondary_mic {
            args.extend([
                "-f".into(),
                "avfoundation".into(),
                "-i".into(),
                format!("none:{mic_idx}"),
                "-map".into(),
                "0:v:0".into(),
                "-map".into(),
                "0:a:0".into(),
                "-map".into(),
                "1:a:0".into(),
            ]);
        }
        if let Some(region) = self.active_region() {
            let n = region.normalized();
            args.extend([
                "-vf".into(),
                format!("crop={}:{}:{}:{}", n.width, n.height, n.x, n.y),
            ]);
        }
        self.append_ffmpeg_output_codec_args(&mut args, primary_audio != "none", true);
        args
    }

    fn append_ffmpeg_output_codec_args(
        &self,
        args: &mut Vec<String>,
        has_audio: bool,
        is_macos: bool,
    ) {
        let crf = self.settings.quality.crf().to_string();
        match self.settings.preset {
            CapturePreset::ProRes4444 => {
                if is_macos {
                    args.extend([
                        "-c:v".into(),
                        "prores_videotoolbox".into(),
                        "-profile:v".into(),
                        "4".into(),
                        "-allow_sw".into(),
                        "1".into(),
                        "-pix_fmt".into(),
                        "p410le".into(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        "4".into(),
                        "-pix_fmt".into(),
                        "yuva444p10le".into(),
                    ]);
                }
            }
            CapturePreset::HevcGrowing | CapturePreset::Hevc10BitVfr => {
                if is_macos {
                    args.extend([
                        "-c:v".into(),
                        "hevc_videotoolbox".into(),
                        "-q:v".into(),
                        self.settings.quality.videotoolbox_q().to_string(),
                        "-pix_fmt".into(),
                        "p010le".into(),
                        "-tag:v".into(),
                        "hvc1".into(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "libx265".into(),
                        "-crf".into(),
                        crf,
                        "-preset".into(),
                        "veryfast".into(),
                        "-pix_fmt".into(),
                        "yuv420p10le".into(),
                        "-tag:v".into(),
                        "hvc1".into(),
                    ]);
                }
            }
            CapturePreset::Av110Bit => {
                args.extend([
                    "-c:v".into(),
                    "libsvtav1".into(),
                    "-crf".into(),
                    crf,
                    "-preset".into(),
                    "8".into(),
                    "-pix_fmt".into(),
                    "yuv420p10le".into(),
                ]);
            }
            CapturePreset::AvcGrowing => {
                if is_macos {
                    args.extend([
                        "-c:v".into(),
                        "h264_videotoolbox".into(),
                        "-q:v".into(),
                        self.settings.quality.videotoolbox_q().to_string(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "libx264".into(),
                        "-crf".into(),
                        crf,
                        "-preset".into(),
                        "veryfast".into(),
                    ]);
                }
                args.extend(["-pix_fmt".into(), "yuv420p".into()]);
            }
        }

        // HDR color signaling for 10-bit capable codecs
        if self.settings.color_space.is_hdr() && self.settings.preset != CapturePreset::AvcGrowing {
            let trc = match self.settings.color_space {
                CaptureColorSpace::HdrPqRec2020 => "smpte2084",
                CaptureColorSpace::HdrHlgRec2020 => "arib-std-b67",
                CaptureColorSpace::SdrRec709 => "bt709",
            };
            args.extend([
                "-color_primaries".into(),
                "bt2020".into(),
                "-colorspace".into(),
                "bt2020nc".into(),
                "-color_trc".into(),
                trc.into(),
            ]);
        }

        if has_audio {
            match self.settings.audio_codec {
                CaptureAudioCodec::Pcm24 => {
                    args.extend([
                        "-c:a".into(),
                        "pcm_s24le".into(),
                        "-ar".into(),
                        "48000".into(),
                    ]);
                }
                CaptureAudioCodec::Aac => {
                    args.extend([
                        "-c:a".into(),
                        "aac".into(),
                        "-b:a".into(),
                        "192k".into(),
                        "-ar".into(),
                        "48000".into(),
                    ]);
                }
            }
        }

        if self.settings.preset.is_growing() {
            args.extend([
                "-movflags".into(),
                "+frag_keyframe+empty_moov+default_base_moof".into(),
            ]);
        } else if self.settings.preset.file_extension() == "mov" {
            args.extend(["-movflags".into(), "+faststart".into()]);
        }

        args.push(self.output_path.to_string_lossy().into_owned());
    }
}

/// Generates a clean timestamped screen capture file path inside `output_dir`.
pub fn generate_capture_output_path(output_dir: &Path, preset: CapturePreset) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = unix_secs_to_utc_parts(secs);
    let ext = preset.file_extension();
    output_dir.join(format!(
        "ScreenCapture_{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}.{ext}"
    ))
}

/// Generates a timestamped screenshot PNG file path inside `output_dir`.
pub fn generate_screenshot_output_path(output_dir: &Path) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = unix_secs_to_utc_parts(secs);
    output_dir.join(format!(
        "Screenshot_{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}.png"
    ))
}

fn unix_secs_to_utc_parts(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let hour = (rem / 3600) as u32;
    let min = ((rem % 3600) / 60) as u32;
    let sec = (rem % 60) as u32;

    // Howard Hinnant's civil_from_days
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d, hour, min, sec)
}

/// Seconds since 1970-01-01 00:00 local for a UTC epoch, with the offset in effect then.
fn local_secs(epoch_secs: u64, utc_offset_at: &dyn Fn(i64) -> i64) -> i64 {
    let t = epoch_secs as i64;
    t.saturating_add(utc_offset_at(t))
}

/// Local wall-clock `"HH:MM"` for a UTC epoch. `utc_offset_at` gives the local offset east
/// of UTC at an instant (e.g. [`crate::local_utc_offset_at`]).
pub fn format_wall_clock_hhmm(epoch_secs: u64, utc_offset_at: &dyn Fn(i64) -> i64) -> String {
    let local = local_secs(epoch_secs, utc_offset_at).rem_euclid(86_400);
    format!("{:02}:{:02}", local / 3600, (local % 3600) / 60)
}

/// `"HH:MM"` when `epoch_secs` falls on the same local day as `now_epoch_secs`, `"tomorrow
/// HH:MM"` on the next day, otherwise `"YYYY-MM-DD HH:MM"` (Swift formats non-today starts
/// with a relative medium date). Each instant uses the offset in effect at it.
pub fn format_wall_clock_with_day(
    epoch_secs: u64,
    now_epoch_secs: u64,
    utc_offset_at: &dyn Fn(i64) -> i64,
) -> String {
    let local_day = |t: u64| local_secs(t, utc_offset_at).div_euclid(86_400);
    let hhmm = format_wall_clock_hhmm(epoch_secs, utc_offset_at);
    match local_day(epoch_secs) - local_day(now_epoch_secs) {
        0 => hhmm,
        1 => format!("tomorrow {hhmm}"),
        _ => {
            let local = local_secs(epoch_secs, utc_offset_at).max(0) as u64;
            let (y, mo, d, _, _, _) = unix_secs_to_utc_parts(local);
            format!("{y:04}-{mo:02}-{d:02} {hhmm}")
        }
    }
}

/// Start of the minute containing `epoch_secs` (Swift `ScheduledCapture.minuteStart`).
pub fn minute_start(epoch_secs: u64) -> u64 {
    epoch_secs - epoch_secs % 60
}

/// A scheduled future screen recording (matches Swift's `ScheduledCapture`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduledCapture {
    pub id: Uuid,
    /// UTC unix epoch seconds when recording should start.
    pub start_epoch_secs: u64,
    /// Optional auto-stop duration in seconds (`None` = record until stopped).
    pub duration_secs: Option<u64>,
    pub label: String,
    /// Snapshot of capture settings at schedule time so firing uses these settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_snapshot: Option<CaptureSettings>,
    /// Target display ID captured at schedule time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<String>,
}

impl ScheduledCapture {
    pub fn new(start_epoch_secs: u64, duration_secs: Option<u64>, label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            start_epoch_secs,
            duration_secs,
            label: label.into(),
            settings_snapshot: None,
            display_id: None,
        }
    }

    pub fn with_snapshot(
        start_epoch_secs: u64,
        duration_secs: Option<u64>,
        label: impl Into<String>,
        settings: CaptureSettings,
        display_id: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            start_epoch_secs,
            duration_secs,
            label: label.into(),
            settings_snapshot: Some(settings),
            display_id,
        }
    }

    pub fn end_epoch_secs(&self) -> Option<u64> {
        self.duration_secs
            .map(|d| self.start_epoch_secs.saturating_add(d))
    }

    /// Auto-stop limit (seconds after the recording starts at `started_epoch_secs`) that ends
    /// the recording at its planned end, however late it started. `None` = until stopped.
    /// Matches Swift `setAutoStop(after: max(1, end.timeIntervalSinceNow))`.
    pub fn auto_stop_after_start(&self, started_epoch_secs: u64) -> Option<u64> {
        self.end_epoch_secs()
            .map(|end| end.saturating_sub(started_epoch_secs).max(1))
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        let self_end = self.end_epoch_secs().unwrap_or(u64::MAX);
        let other_end = other.end_epoch_secs().unwrap_or(u64::MAX);
        self.start_epoch_secs < other_end && other.start_epoch_secs < self_end
    }
}

/// Parses a 24-hour wall-clock `"HH:MM"` string into a delay in seconds from `now_epoch_secs`.
/// `utc_offset_at` gives the local offset east of UTC at an instant (e.g.
/// [`crate::local_utc_offset_at`]), so a start across a daylight saving change still fires at
/// that clock time. If the time has already passed today, schedules for the same clock time
/// tomorrow.
pub fn parse_wall_clock_hhmm_to_delay_secs(
    hhmm: &str,
    now_epoch_secs: u64,
    utc_offset_at: &dyn Fn(i64) -> i64,
) -> Option<u64> {
    let trimmed = hhmm.trim();
    let (h_str, m_str) = trimmed.split_once(':')?;
    let h: i64 = h_str.trim().parse().ok()?;
    let m: i64 = m_str.trim().parse().ok()?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return None;
    }
    let now = now_epoch_secs as i64;
    let today = local_secs(now_epoch_secs, utc_offset_at).div_euclid(86_400);
    let start_on = |day: i64| {
        crate::local_time::local_wall_to_utc(day * 86_400 + h * 3600 + m * 60, utc_offset_at)
    };
    let mut start = start_on(today);
    if start <= now {
        start = start_on(today + 1);
    }
    Some((start - now).max(1) as u64)
}

/// Ordered, non-overlapping queue of scheduled screen captures with disk persistence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduledCaptureQueue {
    entries: Vec<ScheduledCapture>,
}

impl ScheduledCaptureQueue {
    pub fn default_path() -> PathBuf {
        directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|d| d.data_local_dir().join("scheduled_captures.json"))
            .unwrap_or_else(|| PathBuf::from("scheduled_captures.json"))
    }

    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut q: Self = serde_json::from_str(&raw).unwrap_or_default();
        q.entries.sort_by_key(|e| e.start_epoch_secs);
        q
    }

    pub fn load_default() -> Self {
        Self::load_from_path(&Self::default_path())
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        crate::atomic_write_string(path, &json)
    }

    pub fn save_default(&self) {
        let _ = self.save_to_path(&Self::default_path());
    }
    pub fn entries(&self) -> &[ScheduledCapture] {
        &self.entries
    }

    pub fn conflict(&self, candidate: &ScheduledCapture) -> Option<&ScheduledCapture> {
        self.entries
            .iter()
            .find(|e| e.id != candidate.id && e.overlaps(candidate))
    }

    /// Saves or updates an entry. Returns `false` if it overlaps an existing schedule.
    pub fn save(&mut self, entry: ScheduledCapture) -> bool {
        if self.conflict(&entry).is_some() {
            return false;
        }
        self.entries.retain(|e| e.id != entry.id);
        self.entries.push(entry);
        self.entries.sort_by_key(|e| e.start_epoch_secs);
        true
    }

    pub fn remove(&mut self, id: Uuid) {
        self.entries.retain(|e| e.id != id);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Start time for a new recording: the first whole minute at least five minutes from
    /// now and after the last queued recording ends (Swift `suggestedStart`).
    pub fn suggested_start(&self, now_epoch_secs: u64) -> u64 {
        let mut earliest = now_epoch_secs.saturating_add(5 * 60);
        // Entries never overlap, so the last one to start is also the last to end.
        if let Some(last_end) = self.entries.last().and_then(|e| e.end_epoch_secs())
            && last_end > earliest
        {
            earliest = last_end;
        }
        let minute = minute_start(earliest);
        if minute < earliest { minute + 60 } else { minute }
    }

    /// Drops expired entries and pops the next due recording if `now_epoch_secs >= start`.
    pub fn take_due(&mut self, now_epoch_secs: u64) -> Option<ScheduledCapture> {
        // Drop any scheduled entries whose end time has already passed
        self.entries.retain(|e| {
            e.end_epoch_secs()
                .map(|end| end > now_epoch_secs)
                .unwrap_or(true)
        });
        if let Some(first) = self.entries.first()
            && first.start_epoch_secs <= now_epoch_secs
        {
            return Some(self.entries.remove(0));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request(preset: CapturePreset, region: Option<CaptureRegion>) -> CaptureRequest {
        CaptureRequest {
            backend: CaptureBackend::GpuScreenRecorder,
            display: CaptureDisplay {
                id: "DP-1".into(),
                name: "DP-1".into(),
                width: 2560,
                height: 1440,
                x: 0,
                y: 0,
                refresh_hz: Some(120.0),
                is_primary: true,
                supports_hdr: true,
            },
            settings: CaptureSettings {
                preset,
                frame_rate: CaptureFrameRate::Fps60,
                quality: CaptureQuality::VeryHigh,
                include_system_audio: true,
                include_microphone: true,
                microphone_device_id: Some("mic_usb".into()),
                hide_cursor: true,
                region_mode: region.is_some(),
                region,
                ..Default::default()
            },
            output_path: PathBuf::from("/tmp/cap.mov"),
            system_audio_source: Some("default_output".into()),
        }
    }

    #[test]
    fn builds_gsr_growing_and_region_args() {
        let req = sample_request(
            CapturePreset::HevcGrowing,
            Some(CaptureRegion {
                x: 100,
                y: 50,
                width: 1921,
                height: 1081,
            }),
        );
        let args = req.build_gsr_args();
        assert!(args.windows(2).any(|w| w == ["-w", "region"]));
        // Even-aligned normalized region
        assert!(args.windows(2).any(|w| w == ["-region", "1920x1080+100+50"]));
        assert!(args.windows(2).any(|w| w == ["-k", "hevc_10bit"]));
        assert!(args.windows(2).any(|w| w == ["-fm", "cfr"]));
        assert!(args.windows(2).any(|w| w == ["-cursor", "no"]));
        assert!(args.windows(2).any(|w| w == ["-a", "default_output"]));
        assert!(args.windows(2).any(|w| w == ["-a", "mic_usb"]));
        assert!(args.iter().any(|a| a.contains("frag_keyframe")));
    }

    #[test]
    fn gsr_records_every_other_app_when_apps_are_excluded() {
        assert_eq!(gsr_app_inverse_source(&[]), None);
        assert_eq!(gsr_app_inverse_source(&[" ".into()]), None);
        let mut req = sample_request(CapturePreset::HevcGrowing, None);
        req.settings.excluded_audio_apps = vec!["Firefox".into(), "spotify".into()];
        let args = req.build_gsr_args();
        assert!(
            args.windows(2)
                .any(|w| w == ["-a", "app-inverse:Firefox|app-inverse:spotify"]),
            "{args:?}"
        );
        assert!(!args.windows(2).any(|w| w == ["-a", "default_output"]));
        // The microphone stays its own track.
        assert!(args.windows(2).any(|w| w == ["-a", "mic_usb"]));
        assert!(req.backend_warnings().is_empty());
        req.backend = CaptureBackend::WfRecorder;
        assert!(req.backend_warnings().iter().any(|w| w.contains("Excluding app sound")));
    }

    #[test]
    fn builds_x11grab_and_avfoundation_args() {
        let req = sample_request(CapturePreset::ProRes4444, None);
        let x11 = req.build_x11grab_args(":0");
        assert!(x11.windows(2).any(|w| w == ["-f", "x11grab"]));
        assert!(x11.windows(2).any(|w| w == ["-video_size", "2560x1440"]));
        assert!(x11.windows(2).any(|w| w == ["-c:v", "prores_ks"]));

        let mac = req.build_avfoundation_args();
        assert!(mac.windows(2).any(|w| w == ["-f", "avfoundation"]));
        assert!(mac.windows(2).any(|w| w == ["-c:v", "prores_videotoolbox"]));
        assert!(mac.windows(2).any(|w| w == ["-allow_sw", "1"]));
        assert!(mac.windows(2).any(|w| w == ["-pix_fmt", "p410le"]));

        let hevc_req = sample_request(CapturePreset::HevcGrowing, None);
        let mac_hevc = hevc_req.build_avfoundation_args();
        assert!(mac_hevc.windows(2).any(|w| w == ["-c:v", "hevc_videotoolbox"]));
        assert!(mac_hevc.windows(2).any(|w| w == ["-pix_fmt", "p010le"]));
        let wf_args = hevc_req.build_wf_recorder_args();
        assert!(!wf_args.iter().any(|a| a.contains("movflags=")));
    }

    #[test]
    fn scheduled_capture_queue_detects_overlaps_and_takes_due() {
        let mut q = ScheduledCaptureQueue::default();
        assert!(q.save(ScheduledCapture::new(1000, Some(300), "First")));
        // Overlapping 1100..1200 rejected
        assert!(!q.save(ScheduledCapture::new(1100, Some(100), "Overlap")));
        // Non-overlapping 1300..1500 accepted
        assert!(q.save(ScheduledCapture::new(1300, Some(200), "Second")));
        assert_eq!(q.entries().len(), 2);

        assert!(q.take_due(999).is_none());
        let first = q.take_due(1005).expect("first should be due");
        assert_eq!(first.label, "First");
        assert_eq!(q.entries().len(), 1);
    }

    #[test]
    fn formats_wall_clock_times_with_day() {
        // 2027-01-01 00:00:00 UTC = 1798761600
        let midnight = 1_798_761_600;
        let utc = |_| 0;
        assert_eq!(format_wall_clock_hhmm(midnight + 14 * 3600 + 30 * 60, &utc), "14:30");
        assert_eq!(format_wall_clock_hhmm(midnight, &|_| 3600), "01:00");
        assert_eq!(format_wall_clock_hhmm(midnight, &|_| -3600), "23:00");
        let now = midnight + 10 * 3600;
        assert_eq!(format_wall_clock_with_day(now + 3600, now, &utc), "11:00");
        assert_eq!(format_wall_clock_with_day(now + 86_400, now, &utc), "tomorrow 10:00");
        assert_eq!(format_wall_clock_with_day(now + 3 * 86_400, now, &utc), "2027-01-04 10:00");
        // Local offset moves the day boundary: 23:30 UTC is the next day at UTC+1.
        assert_eq!(
            format_wall_clock_with_day(midnight + 23 * 3600 + 1800, now, &|_| 3600),
            "tomorrow 00:30"
        );
        // Across the spring-forward change each instant uses its own offset: 2027-03-28
        // 07:00 UTC is 09:00 CEST, though it is 23:30 CET when this is shown.
        let oslo = crate::local_time::tests::oslo_2027;
        let before_change = 1_806_186_600; // 2027-03-27 22:30 UTC = 23:30 CET
        assert_eq!(
            format_wall_clock_with_day(1_806_217_200, before_change, &oslo),
            "tomorrow 09:00"
        );
    }

    #[test]
    fn wall_clock_start_across_a_dst_change_fires_at_that_clock_time() {
        let oslo = crate::local_time::tests::oslo_2027;
        // 2027-03-27 23:30 CET: "09:00" is 09:00 CEST the next morning, 8.5 h away.
        let before_spring = 1_806_186_600;
        assert_eq!(
            parse_wall_clock_hhmm_to_delay_secs("09:00", before_spring, &oslo),
            Some(8 * 3600 + 1800)
        );
        // Later the same evening is still today.
        assert_eq!(
            parse_wall_clock_hhmm_to_delay_secs("23:45", before_spring, &oslo),
            Some(900)
        );
        // 2027-10-30 23:30 CEST: "09:00" is 09:00 CET, 10.5 h away.
        let before_autumn = 1_824_931_800; // 2027-10-30 21:30 UTC
        assert_eq!(
            parse_wall_clock_hhmm_to_delay_secs("09:00", before_autumn, &oslo),
            Some(10 * 3600 + 1800)
        );
        // The current minute has passed: the same time tomorrow.
        assert_eq!(
            parse_wall_clock_hhmm_to_delay_secs("10:00", 1_798_797_600, &|_| 0),
            Some(86_400)
        );
    }

    #[test]
    fn suggested_start_follows_the_last_entry_on_a_whole_minute() {
        let now = 1_700_000_030; // 50 s past a minute
        let mut q = ScheduledCaptureQueue::default();
        // Empty queue: first whole minute at least five minutes out.
        assert_eq!(q.suggested_start(now), 1_700_000_340);
        assert_eq!(minute_start(1_700_000_340), 1_700_000_340);
        // After the last recording's end when that is later.
        assert!(q.save(ScheduledCapture::new(now + 600, Some(1_800), "a")));
        assert_eq!(q.suggested_start(now), minute_start(now + 2_400) + 60);
        // An open-ended last entry leaves only the five-minute floor.
        let mut open = ScheduledCaptureQueue::default();
        assert!(open.save(ScheduledCapture::new(now + 60, None, "b")));
        assert_eq!(open.suggested_start(now), 1_700_000_340);
    }

    #[test]
    fn region_fits_locked_aspect_ratio_centred() {
        let region = CaptureRegion { x: 100, y: 50, width: 1000, height: 1000 };
        assert_eq!(region.fitted_to_aspect(CaptureAspectLock::Free), region);
        // Too tall for 16:9: full width, centred vertically, even height.
        let wide = region.fitted_to_aspect(CaptureAspectLock::Ratio16x9);
        assert_eq!((wide.width, wide.height), (1000, 562));
        assert_eq!((wide.x, wide.y), (100, 50 + 219));
        // Too wide for 9:16: full height, centred horizontally.
        let tall = region.fitted_to_aspect(CaptureAspectLock::Ratio9x16);
        assert_eq!((tall.width, tall.height), (562, 1000));
        assert_eq!((tall.x, tall.y), (100 + 219, 50));
        let square = CaptureRegion { x: 0, y: 0, width: 1920, height: 1080 }
            .fitted_to_aspect(CaptureAspectLock::Ratio1x1);
        assert_eq!((square.x, square.width, square.height), (420, 1080, 1080));
        assert_eq!(CaptureAspectLock::Ratio3x4.ratio(), Some((3, 4)));
    }

    #[test]
    fn late_scheduled_start_still_stops_at_planned_end() {
        let entry = ScheduledCapture::new(1000, Some(600), "Late");
        // On time: the full duration.
        assert_eq!(entry.auto_stop_after_start(1000), Some(600));
        // Started 4 minutes late (app busy, previous recording overran): only the rest.
        assert_eq!(entry.auto_stop_after_start(1240), Some(360));
        // At or past the planned end: stop right away rather than record unbounded.
        assert_eq!(entry.auto_stop_after_start(1600), Some(1));
        assert_eq!(entry.auto_stop_after_start(5000), Some(1));
        // "Until stopped" entries have no planned end.
        let open = ScheduledCapture::new(1000, None, "Open");
        assert_eq!(open.auto_stop_after_start(1240), None);
    }

    #[test]
    fn hdr_audio_codec_videotoolbox_quality_and_schedule_persistence() {
        let mut req = sample_request(CapturePreset::HevcGrowing, None);
        req.settings.color_space = CaptureColorSpace::HdrPqRec2020;
        req.settings.audio_codec = CaptureAudioCodec::Pcm24;
        req.settings.quality = CaptureQuality::Ultra;

        let gsr = req.build_gsr_args();
        assert!(gsr.windows(2).any(|w| w == ["-k", "hevc_hdr"]));
        assert!(gsr.windows(2).any(|w| w == ["-ac", "flac"]));

        let mac = req.build_avfoundation_args();
        assert!(mac.windows(2).any(|w| w == ["-q:v", "92"]));
        assert!(mac.windows(2).any(|w| w == ["-color_primaries", "bt2020"]));
        assert!(mac.windows(2).any(|w| w == ["-color_trc", "smpte2084"]));
        assert!(mac.windows(2).any(|w| w == ["-c:a", "pcm_s24le"]));

        // Backend warnings detect ProRes fallback on GSR
        req.settings.preset = CapturePreset::ProRes4444;
        assert!(!req.backend_warnings().is_empty());

        // Wall-clock HH:MM parser
        assert_eq!(parse_wall_clock_hhmm_to_delay_secs("01:30", 3600, &|_| 0), Some(1800));
        assert!(parse_wall_clock_hhmm_to_delay_secs("25:00", 3600, &|_| 0).is_none());

        // ScheduledCaptureQueue disk persistence with settings snapshot
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedules.json");
        let mut q = ScheduledCaptureQueue::default();
        assert!(q.save(ScheduledCapture::with_snapshot(
            2000,
            Some(600),
            "Nightly HDR",
            req.settings.clone(),
            Some("DP-1".into()),
        )));
        q.save_to_path(&path).unwrap();
        let loaded = ScheduledCaptureQueue::load_from_path(&path);
        assert_eq!(loaded.entries().len(), 1);
        assert_eq!(loaded.entries()[0].display_id.as_deref(), Some("DP-1"));
        assert_eq!(
            loaded.entries()[0]
                .settings_snapshot
                .as_ref()
                .map(|s| s.color_space),
            Some(CaptureColorSpace::HdrPqRec2020)
        );
    }
}
