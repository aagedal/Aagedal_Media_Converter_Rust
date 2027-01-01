use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How an external replacement audio track is combined with the source clip
/// (ported from Swift `MediaAdjustmentsView.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ReplacementAudioMode {
    /// Replace source audio completely with the external audio file.
    #[default]
    Replace,
    /// Mix source audio and the external audio file together via `amix`.
    Mix,
    /// Keep original audio tracks and add the external audio file as an additional selectable track.
    AddTrack,
}

impl ReplacementAudioMode {
    pub const ALL: &'static [Self] = &[Self::Replace, Self::Mix, Self::AddTrack];

    pub fn label(self) -> &'static str {
        match self {
            Self::Replace => "Replace Audio",
            Self::Mix => "Mix with Original",
            Self::AddTrack => "Add Separate Track",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Replace => "Replace",
            Self::Mix => "Mix",
            Self::AddTrack => "Add Track",
        }
    }
}

/// HDR-to-SDR tonemapping operator applied via FFmpeg `zscale` + `tonemap`
/// and previewed live in `libmpv` via `tone-mapping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HdrTonemapAlgorithm {
    #[default]
    Off,
    Hable,
    Mobius,
    Reinhard,
    Bt2390,
}

impl HdrTonemapAlgorithm {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::Hable,
        Self::Mobius,
        Self::Reinhard,
        Self::Bt2390,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Hable => "Hable (Filmic)",
            Self::Mobius => "Mobius",
            Self::Reinhard => "Reinhard",
            Self::Bt2390 => "BT.2390 (Broadcast)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Hable => "Hable",
            Self::Mobius => "Mobius",
            Self::Reinhard => "Reinhard",
            Self::Bt2390 => "BT.2390",
        }
    }

    pub fn mpv_value(self) -> &'static str {
        match self {
            Self::Off => "auto",
            Self::Hable => "hable",
            Self::Mobius => "mobius",
            Self::Reinhard => "reinhard",
            Self::Bt2390 => "bt.2390",
        }
    }

    pub fn ffmpeg_filter(self) -> Option<String> {
        let algo = match self {
            Self::Off => return None,
            Self::Hable => "hable",
            Self::Mobius => "mobius",
            Self::Reinhard => "reinhard",
            // FFmpeg's `tonemap` filter supports hable/mobius/reinhard/clip/linear/gamma;
            // BT.2390 maps cleanly to mobius with soft roll-off when libplacebo isn't compiled in.
            Self::Bt2390 => "mobius",
        };
        Some(format!(
            "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap={algo}:desat=0,zscale=t=bt709:m=bt709:r=tv"
        ))
    }

    pub fn parse_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "hable" | "filmic" => Some(Self::Hable),
            "mobius" => Some(Self::Mobius),
            "reinhard" => Some(Self::Reinhard),
            "bt2390" | "bt.2390" => Some(Self::Bt2390),
            _ => None,
        }
    }
}

/// Optional constant frame rate (CFR) delivery override for re-encoding presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TargetFrameRate {
    #[default]
    Source,
    Fps23976,
    Fps24,
    Fps25,
    Fps2997,
    Fps30,
    Fps50,
    Fps5994,
    Fps60,
}

impl TargetFrameRate {
    pub const ALL: &'static [Self] = &[
        Self::Source,
        Self::Fps23976,
        Self::Fps24,
        Self::Fps25,
        Self::Fps2997,
        Self::Fps30,
        Self::Fps50,
        Self::Fps5994,
        Self::Fps60,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Fps23976 => "23.976",
            Self::Fps24 => "24",
            Self::Fps25 => "25",
            Self::Fps2997 => "29.97",
            Self::Fps30 => "30",
            Self::Fps50 => "50",
            Self::Fps5994 => "59.94",
            Self::Fps60 => "60",
        }
    }

    pub fn ffmpeg_rate(self) -> Option<&'static str> {
        match self {
            Self::Source => None,
            Self::Fps23976 => Some("24000/1001"),
            Self::Fps24 => Some("24"),
            Self::Fps25 => Some("25"),
            Self::Fps2997 => Some("30000/1001"),
            Self::Fps30 => Some("30"),
            Self::Fps50 => Some("50"),
            Self::Fps5994 => Some("60000/1001"),
            Self::Fps60 => Some("60"),
        }
    }

    pub fn parse_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "source" | "auto" | "" => Some(Self::Source),
            "23.976" | "23.98" | "24000/1001" => Some(Self::Fps23976),
            "24" => Some(Self::Fps24),
            "25" => Some(Self::Fps25),
            "29.97" | "30000/1001" => Some(Self::Fps2997),
            "30" => Some(Self::Fps30),
            "50" => Some(Self::Fps50),
            "59.94" | "60000/1001" => Some(Self::Fps5994),
            "60" => Some(Self::Fps60),
            _ => None,
        }
    }
}

/// Rotation applied during video re-encoding (mirrors Swift `MediaAdjustments.Rotation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VideoRotation {
    #[default]
    None,
    Clockwise90,
    Rotate180,
    CounterClockwise90,
}

impl VideoRotation {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Clockwise90,
        Self::Rotate180,
        Self::CounterClockwise90,
    ];

    pub fn degrees(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Clockwise90 => 90,
            Self::Rotate180 => 180,
            Self::CounterClockwise90 => 270,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "0°",
            Self::Clockwise90 => "90° CW",
            Self::Rotate180 => "180°",
            Self::CounterClockwise90 => "90° CCW",
        }
    }

    pub fn ffmpeg_filter(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Clockwise90 => Some("transpose=1"),
            Self::Rotate180 => Some("transpose=2,transpose=2"),
            Self::CounterClockwise90 => Some("transpose=2"),
        }
    }
}

/// Per-item picture and sound adjustments applied during re-encoding
/// (ported from Swift `MediaAdjustments.swift` + `MediaAdjustmentsPlan.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaAdjustments {
    #[serde(default)]
    pub rotation: VideoRotation,
    #[serde(default)]
    pub flip_horizontal: bool,
    #[serde(default)]
    pub flip_vertical: bool,
    /// Playback speed multiplier (`0.25..=4.0`). `2.0` halves duration; audio keeps pitch.
    #[serde(default = "default_speed")]
    pub speed: f64,
    /// Deinterlace via `bwdif` before scaling/encoding.
    #[serde(default)]
    pub deinterlace: bool,
    /// Video fade-in duration in seconds (`0.0` = disabled).
    #[serde(default)]
    pub video_fade_in: f64,
    /// Video fade-out duration in seconds (`0.0` = disabled).
    #[serde(default)]
    pub video_fade_out: f64,
    /// Audio fade-in duration in seconds (`0.0` = disabled).
    #[serde(default)]
    pub audio_fade_in: f64,
    /// Audio fade-out duration in seconds (`0.0` = disabled).
    #[serde(default)]
    pub audio_fade_out: f64,
    /// Audio volume gain in dB (`-30.0..=+24.0`, `0.0` = unity).
    #[serde(default)]
    pub audio_gain_db: f64,
    /// "Apply volume to export" is on even at 0 dB (Swift `audioGain != nil`). A non-zero
    /// `audio_gain_db` counts as on regardless; see [`Self::export_volume_on`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub export_volume_enabled: bool,
    /// Audio delay/advance offset in milliseconds (`-5000..=5000`).
    #[serde(default)]
    pub audio_offset_ms: i32,
    /// Optional external audio/movie file used to replace or mix with the clip's audio.
    #[serde(default)]
    pub replacement_audio_path: Option<PathBuf>,
    /// Whether `replacement_audio_path` replaces original audio or mixes with it.
    #[serde(default)]
    pub replacement_audio_mode: ReplacementAudioMode,
    /// HDR-to-SDR tonemapping operator (`Off` by default).
    #[serde(default)]
    pub hdr_tonemap: HdrTonemapAlgorithm,
    /// Optional 3D `.cube` LUT file applied via FFmpeg `lut3d` and live `libmpv` preview.
    #[serde(default)]
    pub lut_path: Option<PathBuf>,
    /// Picture brightness offset (`-1.0..=1.0`, default `0.0`).
    #[serde(default)]
    pub brightness: f64,
    /// Picture contrast multiplier (`0.0..=2.0`, default `1.0`).
    #[serde(default = "default_one")]
    pub contrast: f64,
    /// Picture saturation multiplier (`0.0..=3.0`, default `1.0`).
    #[serde(default = "default_one")]
    pub saturation: f64,
    /// Picture gamma (`0.1..=4.0`, default `1.0`).
    #[serde(default = "default_one")]
    pub gamma: f64,
    /// Optional output CFR frame rate override (`Source` keeps input cadence).
    #[serde(default)]
    pub target_fps: TargetFrameRate,
}

fn default_speed() -> f64 {
    1.0
}

fn default_one() -> f64 {
    1.0
}

impl Default for MediaAdjustments {
    fn default() -> Self {
        Self {
            rotation: VideoRotation::None,
            flip_horizontal: false,
            flip_vertical: false,
            speed: 1.0,
            deinterlace: false,
            video_fade_in: 0.0,
            video_fade_out: 0.0,
            audio_fade_in: 0.0,
            audio_fade_out: 0.0,
            audio_gain_db: 0.0,
            export_volume_enabled: false,
            audio_offset_ms: 0,
            replacement_audio_path: None,
            replacement_audio_mode: ReplacementAudioMode::Replace,
            hdr_tonemap: HdrTonemapAlgorithm::Off,
            lut_path: None,
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            target_fps: TargetFrameRate::Source,
        }
    }
}

impl MediaAdjustments {
    pub const MIN_SPEED: f64 = 0.25;
    pub const MAX_SPEED: f64 = 4.0;
    pub const MIN_GAIN_DB: f64 = -30.0;
    pub const MAX_GAIN_DB: f64 = 24.0;

    pub fn clamped_speed(&self) -> f64 {
        if self.speed.is_finite() {
            self.speed.clamp(Self::MIN_SPEED, Self::MAX_SPEED)
        } else {
            1.0
        }
    }

    pub fn has_speed_change(&self) -> bool {
        (self.clamped_speed() - 1.0).abs() > 0.001
    }

    pub fn has_lut(&self) -> bool {
        self.lut_path
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty())
    }

    pub fn has_color_eq(&self) -> bool {
        self.brightness.abs() > 0.005
            || (self.contrast - 1.0).abs() > 0.005
            || (self.saturation - 1.0).abs() > 0.005
            || (self.gamma - 1.0).abs() > 0.005
    }

    pub fn has_video_adjustments(&self) -> bool {
        self.rotation != VideoRotation::None
            || self.flip_horizontal
            || self.flip_vertical
            || self.has_speed_change()
            || self.deinterlace
            || self.video_fade_in > 0.001
            || self.video_fade_out > 0.001
            || self.hdr_tonemap != HdrTonemapAlgorithm::Off
            || self.has_lut()
            || self.has_color_eq()
            || self.target_fps != TargetFrameRate::Source
    }

    pub fn has_video_only_adjustments(&self) -> bool {
        self.rotation != VideoRotation::None
            || self.flip_horizontal
            || self.flip_vertical
            || self.deinterlace
            || self.video_fade_in > 0.001
            || self.video_fade_out > 0.001
            || self.hdr_tonemap != HdrTonemapAlgorithm::Off
            || self.has_lut()
            || self.has_color_eq()
            || self.target_fps != TargetFrameRate::Source
    }

    pub fn has_replacement_audio(&self) -> bool {
        self.replacement_audio_path
            .as_ref()
            .is_some_and(|p| !p.as_os_str().is_empty())
    }

    pub fn has_audio_adjustments(&self) -> bool {
        self.has_speed_change()
            || self.audio_fade_in > 0.001
            || self.audio_fade_out > 0.001
            || self.audio_gain_db.abs() > 0.05
            || self.audio_offset_ms != 0
            || self.has_replacement_audio()
    }

    pub fn is_active(&self) -> bool {
        self.has_video_adjustments() || self.has_audio_adjustments()
    }

    /// Whether the trim view's "Apply volume to export" is on, including on at 0 dB.
    pub fn export_volume_on(&self) -> bool {
        self.export_volume_enabled || self.audio_gain_db.abs() > 0.05
    }

    /// Whether these adjustments are worth keeping on an item: active, or export volume
    /// switched on at 0 dB (which changes nothing in the encode but must survive a reload).
    pub fn should_keep(&self) -> bool {
        self.is_active() || self.export_volume_enabled
    }

    /// Output duration after applying the speed multiplier.
    pub fn adjusted_duration(&self, trimmed_duration: Option<f64>) -> Option<f64> {
        let dur = trimmed_duration?;
        let speed = self.clamped_speed();
        Some((dur / speed).max(0.01))
    }

    /// Proactive UI capability check: explains when `preset` disables adjustments or restricts
    /// them to picture-only / audio-only, even when no adjustment is active yet.
    pub fn preset_support(preset: crate::preset::ExportPreset) -> (bool, bool, Option<String>) {
        use crate::preset::ExportPreset;
        match preset {
            ExportPreset::StreamCopy
            | ExportPreset::Dcp
            | ExportPreset::Imf
            | ExportPreset::Av2
            | ExportPreset::WaveformVideo => (
                false,
                false,
                Some(format!(
                    "Adjustments require a re-encoding preset and are disabled for {}.",
                    preset.display_name()
                )),
            ),
            ExportPreset::ImageSequence => (
                true,
                false,
                Some("Image Sequence supports picture adjustments only (audio disabled).".to_string()),
            ),
            ExportPreset::AudioOnly => (
                false,
                true,
                Some("Audio Only supports audio and speed adjustments only (picture disabled).".to_string()),
            ),
            _ => (true, true, None),
        }
    }

    /// Validates whether these adjustments are compatible with `preset` (Swift 4.8 policy).
    /// Stream Copy, DCP, IMF, AV2, and Waveform Video refuse active adjustments before encoding;
    /// Image Sequence accepts picture adjustments only.
    pub fn validate_for_preset(&self, preset: crate::preset::ExportPreset) -> Result<(), String> {
        if !self.is_active() {
            return Ok(());
        }
        use crate::preset::ExportPreset;
        match preset {
            ExportPreset::StreamCopy
            | ExportPreset::Dcp
            | ExportPreset::Imf
            | ExportPreset::Av2
            | ExportPreset::WaveformVideo => Err(format!(
                "Adjustments require a re-encoding preset and are not supported by {}.",
                preset.display_name()
            )),
            ExportPreset::ImageSequence if self.has_audio_adjustments() => Err(
                "Image Sequence supports picture adjustments only; clear audio adjustments before encoding."
                    .to_string(),
            ),
            ExportPreset::AudioOnly if self.has_video_only_adjustments() => Err(
                "Audio Only supports audio and speed adjustments only; clear picture adjustments before encoding."
                    .to_string(),
            ),
            _ => Ok(()),
        }
    }

    /// Deinterlace filter (`bwdif`) that must run at the very start of `-vf` BEFORE any scaling or cropping.
    pub fn deinterlace_video_filter(&self) -> Option<&'static str> {
        self.deinterlace.then_some("bwdif=mode=0:parity=-1:deint=1")
    }

    /// Picture geometry filters (rotation & flips) that run after deinterlacing/crop and before broadcast scaling/padding.
    pub fn geometry_video_filters(&self) -> Vec<String> {
        let mut filters = Vec::new();
        if let Some(rot) = self.rotation.ffmpeg_filter() {
            filters.push(rot.to_string());
        }
        if self.flip_horizontal {
            filters.push("hflip".to_string());
        }
        if self.flip_vertical {
            filters.push("vflip".to_string());
        }
        filters
    }

    /// Picture geometry & deinterlace filters that must run BEFORE broadcast scaling/padding
    /// and BEFORE upright subtitle burn-in.
    pub fn transform_video_filters(&self) -> Vec<String> {
        let mut filters = Vec::new();
        if let Some(deint) = self.deinterlace_video_filter() {
            filters.push(deint.to_string());
        }
        filters.extend(self.geometry_video_filters());
        filters
    }

    /// Timeline filters (speed `setpts` and fades) that run AFTER subtitle burn-in on the output timeline.
    pub fn post_subtitle_video_filters(&self, trimmed_duration: Option<f64>) -> Vec<String> {
        let mut filters = Vec::new();
        if self.has_speed_change() {
            let factor = 1.0 / self.clamped_speed();
            filters.push(format!("setpts={factor:.6}*PTS"));
        }
        let out_dur = self.adjusted_duration(trimmed_duration);
        if self.video_fade_in > 0.001 {
            let d = self.video_fade_in.clamp(0.05, 60.0);
            filters.push(format!("fade=t=in:st=0:d={d:.3}"));
        }
        if self.video_fade_out > 0.001
            && let Some(total) = out_dur
        {
            let d = self.video_fade_out.clamp(0.05, total.max(0.05));
            let st = (total - d).max(0.0);
            filters.push(format!("fade=t=out:st={st:.3}:d={d:.3}"));
        }
        filters
    }

    /// Color pipeline filters (HDR-to-SDR tonemapping, 3D `.cube` LUT, and EQ) that run
    /// after geometry/deinterlace and before upright subtitle burn-in and fades.
    pub fn color_video_filters(&self) -> Vec<String> {
        let mut filters = Vec::new();
        if let Some(tm) = self.hdr_tonemap.ffmpeg_filter() {
            filters.push(tm);
        }
        if let Some(path) = self
            .lut_path
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
        {
            let escaped = escape_ffmpeg_filter_path(&path.to_string_lossy());
            filters.push(format!("lut3d=file='{escaped}'"));
        }
        if self.has_color_eq() {
            let b = self.brightness.clamp(-1.0, 1.0);
            let c = self.contrast.clamp(0.0, 2.0);
            let s = self.saturation.clamp(0.0, 3.0);
            let g = self.gamma.clamp(0.1, 4.0);
            filters.push(format!(
                "eq=brightness={b:.3}:contrast={c:.3}:saturation={s:.3}:gamma={g:.3}"
            ));
        }
        filters
    }

    /// Builds ordered FFmpeg video filter clauses for these adjustments.
    /// `trimmed_duration` is the pre-speed trimmed duration (used to compute fade-out start).
    pub fn video_filters(&self, trimmed_duration: Option<f64>) -> Vec<String> {
        let mut filters = self.transform_video_filters();
        filters.extend(self.color_video_filters());
        filters.extend(self.post_subtitle_video_filters(trimmed_duration));
        filters
    }

    /// Builds ordered FFmpeg audio filter clauses for these adjustments.
    pub fn audio_filters(&self, trimmed_duration: Option<f64>) -> Vec<String> {
        self.audio_filters_with_options(trimmed_duration, false, false)
    }

    /// Extended audio filter builder supporting replacement-audio rules:
    /// - `skip_gain`: omits source `audio_gain_db` when audio is replaced with an external file
    /// - `fit_to_duration`: appends `apad,atrim=duration=<out_dur>` when offset or replacement
    ///   audio must match the target timeline duration cleanly.
    pub fn audio_filters_with_options(
        &self,
        trimmed_duration: Option<f64>,
        skip_gain: bool,
        fit_to_duration: bool,
    ) -> Vec<String> {
        let mut filters = Vec::new();

        if self.audio_offset_ms > 0 {
            let ms = self.audio_offset_ms.min(30_000);
            filters.push(format!("adelay={ms}:all=1"));
        } else if self.audio_offset_ms < 0 {
            let trim_s = ((-(self.audio_offset_ms as i64)).min(30_000) as f64) / 1000.0;
            filters.push(format!("atrim=start={trim_s:.3},asetpts=PTS-STARTPTS"));
        }

        if self.has_speed_change() {
            filters.extend(chained_atempo_filters(self.clamped_speed()));
        }

        if !skip_gain && self.audio_gain_db.abs() > 0.05 {
            let db = self
                .audio_gain_db
                .clamp(Self::MIN_GAIN_DB, Self::MAX_GAIN_DB);
            filters.push(format!("volume={db:.2}dB"));
        }

        let out_dur = self.adjusted_duration(trimmed_duration);
        if fit_to_duration
            && (self.audio_offset_ms != 0 || self.has_replacement_audio())
            && let Some(total) = out_dur
        {
            filters.push(format!("apad,atrim=duration={total:.3}"));
        }

        if self.audio_fade_in > 0.001 {
            let d = self.audio_fade_in.clamp(0.05, 60.0);
            filters.push(format!("afade=t=in:st=0:d={d:.3}"));
        }
        if self.audio_fade_out > 0.001
            && let Some(total) = out_dur
        {
            let d = self.audio_fade_out.clamp(0.05, total.max(0.05));
            let st = (total - d).max(0.0);
            filters.push(format!("afade=t=out:st={st:.3}:d={d:.3}"));
        }

        filters
    }

    /// Compact summary pill text for queue cards and inspector headers.
    pub fn short_badge(&self) -> Option<String> {
        if !self.is_active() {
            return None;
        }
        let mut parts = Vec::new();
        if self.rotation != VideoRotation::None {
            parts.push(self.rotation.label().to_string());
        }
        if self.flip_horizontal {
            parts.push("FlipH".into());
        }
        if self.flip_vertical {
            parts.push("FlipV".into());
        }
        if self.deinterlace {
            parts.push("Deint".into());
        }
        if self.has_speed_change() {
            parts.push(format!("{:.2}x", self.clamped_speed()));
        }
        if self.video_fade_in > 0.001 || self.video_fade_out > 0.001 {
            parts.push("VFade".into());
        }
        if self.audio_fade_in > 0.001 || self.audio_fade_out > 0.001 {
            parts.push("AFade".into());
        }
        if self.audio_gain_db.abs() > 0.05 {
            parts.push(format!("{:+.1}dB", self.audio_gain_db));
        }
        if self.audio_offset_ms != 0 {
            parts.push(format!("{:+}ms", self.audio_offset_ms));
        }
        if self.has_replacement_audio() {
            parts.push(match self.replacement_audio_mode {
                ReplacementAudioMode::Replace => "Ext Audio".into(),
                ReplacementAudioMode::Mix => "Mix Audio".into(),
                ReplacementAudioMode::AddTrack => "+Audio Track".into(),
            });
        }
        if self.hdr_tonemap != HdrTonemapAlgorithm::Off {
            parts.push(format!("HDR→SDR {}", self.hdr_tonemap.short_label()));
        }
        if self.has_lut() {
            parts.push("3D LUT".into());
        }
        if self.has_color_eq() {
            parts.push("EQ".into());
        }
        if self.target_fps != TargetFrameRate::Source {
            parts.push(format!("{}fps", self.target_fps.label()));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" · "))
        }
    }
}

/// Escapes a filesystem path for safe embedding inside single-quoted FFmpeg filter arguments
/// (e.g., `lut3d=file='...'`, `subtitles='...'`). Inside Level-1 single quotes, `[`, `]`, `,`, `;`
/// are already literal; only `\`, `:`, and `'` require Level-2 escaping.
pub fn escape_ffmpeg_filter_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for ch in path.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str("'\\\\\\''"),
            _ => out.push(ch),
        }
    }
    out
}

/// Decomposes a speed multiplier (`0.25..=4.0`) into FFmpeg `atempo` filters (each strictly in `0.5..=2.0`).
pub fn chained_atempo_filters(speed: f64) -> Vec<String> {
    let mut remaining = speed.clamp(MediaAdjustments::MIN_SPEED, MediaAdjustments::MAX_SPEED);
    let mut filters = Vec::new();
    while remaining > 2.0001 {
        filters.push("atempo=2.0".to_string());
        remaining /= 2.0;
    }
    while remaining < 0.4999 {
        filters.push("atempo=0.5".to_string());
        remaining *= 2.0;
    }
    if (remaining - 1.0).abs() > 0.0005 {
        filters.push(format!("atempo={remaining:.4}"));
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_adjustments_are_inactive() {
        let adj = MediaAdjustments::default();
        assert!(!adj.is_active());
        assert!(adj.video_filters(Some(10.0)).is_empty());
        assert!(adj.audio_filters(Some(10.0)).is_empty());
        assert!(adj.short_badge().is_none());
    }

    #[test]
    fn builds_video_and_audio_filters_with_chained_atempo() {
        let adj = MediaAdjustments {
            rotation: VideoRotation::Clockwise90,
            flip_horizontal: true,
            flip_vertical: false,
            speed: 4.0,
            deinterlace: true,
            video_fade_in: 0.5,
            video_fade_out: 1.0,
            audio_fade_in: 0.5,
            audio_fade_out: 1.0,
            audio_gain_db: 3.5,
            audio_offset_ms: 150,
            ..Default::default()
        };
        assert!(adj.is_active());
        assert_eq!(adj.adjusted_duration(Some(20.0)), Some(5.0));

        let vf = adj.video_filters(Some(20.0));
        assert_eq!(vf[0], "bwdif=mode=0:parity=-1:deint=1");
        assert_eq!(vf[1], "transpose=1");
        assert_eq!(vf[2], "hflip");
        assert_eq!(vf[3], "setpts=0.250000*PTS");
        assert_eq!(vf[4], "fade=t=in:st=0:d=0.500");
        assert_eq!(vf[5], "fade=t=out:st=4.000:d=1.000");

        let af = adj.audio_filters(Some(20.0));
        assert_eq!(af[0], "adelay=150:all=1");
        assert_eq!(af[1], "atempo=2.0");
        assert_eq!(af[2], "atempo=2.0000");
        assert_eq!(af[3], "volume=3.50dB");
        assert_eq!(af[4], "afade=t=in:st=0:d=0.500");
        assert_eq!(af[5], "afade=t=out:st=4.000:d=1.000");
    }

    #[test]
    fn slow_motion_chains_atempo_below_half() {
        assert_eq!(
            chained_atempo_filters(0.25),
            vec!["atempo=0.5".to_string(), "atempo=0.5000".to_string()]
        );
    }

    #[test]
    fn negative_audio_offset_uses_atrim() {
        let adj = MediaAdjustments {
            audio_offset_ms: -250,
            ..Default::default()
        };
        let af = adj.audio_filters(Some(10.0));
        assert_eq!(af, vec!["atrim=start=0.250,asetpts=PTS-STARTPTS"]);
    }

    #[test]
    fn i32_min_audio_offset_does_not_overflow() {
        let adj = MediaAdjustments {
            audio_offset_ms: i32::MIN,
            ..Default::default()
        };
        let af = adj.audio_filters(Some(10.0));
        assert_eq!(af, vec!["atrim=start=30.000,asetpts=PTS-STARTPTS"]);
    }

    #[test]
    fn validates_adjustments_against_preset_capabilities() {
        use crate::ExportPreset;

        let video_adj = MediaAdjustments {
            rotation: VideoRotation::Clockwise90,
            ..Default::default()
        };
        assert!(video_adj.validate_for_preset(ExportPreset::H264).is_ok());
        assert!(video_adj.validate_for_preset(ExportPreset::StreamCopy).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::Av2).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::Dcp).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::Imf).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::WaveformVideo).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::AudioOnly).is_err());
        assert!(video_adj.validate_for_preset(ExportPreset::ImageSequence).is_ok());

        let audio_adj = MediaAdjustments {
            audio_gain_db: 3.0,
            ..Default::default()
        };
        assert!(audio_adj.validate_for_preset(ExportPreset::AudioOnly).is_ok());
        assert!(audio_adj.validate_for_preset(ExportPreset::ImageSequence).is_err());
    }

    #[test]
    fn export_volume_can_be_on_at_zero_db_and_survives_a_round_trip() {
        let off = MediaAdjustments::default();
        assert!(!off.export_volume_on());
        assert!(!off.should_keep());

        let on_at_zero = MediaAdjustments {
            export_volume_enabled: true,
            ..Default::default()
        };
        assert!(on_at_zero.export_volume_on());
        assert!(!on_at_zero.is_active(), "0 dB changes nothing in the encode");
        assert!(on_at_zero.should_keep());
        let json = serde_json::to_string(&on_at_zero).unwrap();
        let back: MediaAdjustments = serde_json::from_str(&json).unwrap();
        assert!(back.export_volume_on());

        // Older saves without the flag: a non-zero gain still reads as on.
        let legacy: MediaAdjustments = serde_json::from_str(r#"{"audio_gain_db": 3.0}"#).unwrap();
        assert!(legacy.export_volume_on());
        assert!(!legacy.export_volume_enabled);
    }
}
