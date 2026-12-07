use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LoudnessTarget {
    #[default]
    Off,
    EbuR128,
    AtscA85,
    Streaming,
    Podcast,
    Custom,
}

impl LoudnessTarget {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::EbuR128,
        Self::AtscA85,
        Self::Streaming,
        Self::Podcast,
        Self::Custom,
    ];

    pub const PRESETS: &'static [Self] = &[
        Self::EbuR128,
        Self::AtscA85,
        Self::Streaming,
        Self::Podcast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::EbuR128 => "EBU R128 (-23)",
            Self::AtscA85 => "ATSC A/85 (-24)",
            Self::Streaming => "Web / YT (-14)",
            Self::Podcast => "Podcast (-16)",
            Self::Custom => "Custom",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::EbuR128 => "EBU -23",
            Self::AtscA85 => "ATSC -24",
            Self::Streaming => "Web -14",
            Self::Podcast => "Pod -16",
            Self::Custom => "Custom",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Off => "No loudness normalization applied.",
            Self::EbuR128 => "European broadcast standard (-23 LUFS, LRA 7 LU, -1.0 dBTP).",
            Self::AtscA85 => "North American broadcast standard (-24 LUFS, LRA 7 LU, -2.0 dBTP).",
            Self::Streaming => "Streaming & YouTube/Spotify loudness (-14 LUFS, LRA 11 LU, -1.0 dBTP).",
            Self::Podcast => "Podcast & spoken-word stereo standard (-16 LUFS, LRA 9 LU, -1.5 dBTP).",
            Self::Custom => "User-specified LUFS, LRA, and True Peak ceiling.",
        }
    }

    /// Returns `(target_lufs, target_lra, target_tp)` for standard presets.
    pub fn default_values(self) -> (f64, f64, f64) {
        match self {
            Self::Off | Self::EbuR128 => (-23.0, 7.0, -1.0),
            Self::AtscA85 => (-24.0, 7.0, -2.0),
            Self::Streaming => (-14.0, 11.0, -1.0),
            Self::Podcast => (-16.0, 9.0, -1.5),
            Self::Custom => (-16.0, 9.0, -1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessConfig {
    pub target: LoudnessTarget,
    pub target_lufs: f64,
    pub target_lra: f64,
    pub target_tp: f64,
    #[serde(default = "default_true")]
    pub two_pass: bool,
}

fn default_true() -> bool {
    true
}

impl Default for LoudnessConfig {
    fn default() -> Self {
        let (i, lra, tp) = LoudnessTarget::EbuR128.default_values();
        Self {
            target: LoudnessTarget::Off,
            target_lufs: i,
            target_lra: lra,
            target_tp: tp,
            two_pass: true,
        }
    }
}

impl LoudnessConfig {
    pub fn for_target(target: LoudnessTarget) -> Self {
        let (i, lra, tp) = target.default_values();
        Self {
            target,
            target_lufs: i,
            target_lra: lra,
            target_tp: tp,
            two_pass: true,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.target != LoudnessTarget::Off
    }

    /// Returns clamped `(I, LRA, TP)` within FFmpeg `loudnorm` valid bounds.
    pub fn effective_targets(&self) -> (f64, f64, f64) {
        let (i, lra, tp) = match self.target {
            LoudnessTarget::Custom => (self.target_lufs, self.target_lra, self.target_tp),
            other => other.default_values(),
        };
        (
            i.clamp(-70.0, -5.0),
            lra.clamp(1.0, 50.0),
            tp.clamp(-9.0, 0.0),
        )
    }

    /// Pass 1 / single-pass dynamic `loudnorm` filter clause.
    pub fn to_single_pass_filter(&self) -> String {
        let (i, lra, tp) = self.effective_targets();
        format!("loudnorm=I={i:.1}:LRA={lra:.1}:TP={tp:.1}")
    }

    /// Pass 1 analysis-only `loudnorm` filter clause that emits JSON statistics to stderr.
    pub fn to_measure_filter(&self) -> String {
        let (i, lra, tp) = self.effective_targets();
        format!("loudnorm=I={i:.1}:LRA={lra:.1}:TP={tp:.1}:print_format=json")
    }

    /// Pass 2 linear `loudnorm` filter clause using Pass 1 measurements.
    /// Falls back to single-pass if measurement contains non-finite values (e.g. pure silence).
    pub fn to_two_pass_filter(&self, measured: &LoudnessMeasurement) -> String {
        if !measured.is_usable_for_two_pass() {
            return self.to_single_pass_filter();
        }
        let (i, lra, tp) = self.effective_targets();
        format!(
            "loudnorm=I={i:.1}:LRA={lra:.1}:TP={tp:.1}:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:measured_thresh={:.2}:offset={:.2}:linear=true",
            measured.input_i,
            measured.input_tp,
            measured.input_lra,
            measured.input_thresh,
            measured.target_offset,
        )
    }

    pub fn short_badge(&self) -> Option<String> {
        if !self.is_enabled() {
            return None;
        }
        let (i, _, _) = self.effective_targets();
        let pass = if self.two_pass { " 2P" } else { "" };
        Some(format!("{i:.0} LUFS{pass}"))
    }
}

/// Measurements produced by FFmpeg's `loudnorm=print_format=json` filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessMeasurement {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
}

impl LoudnessMeasurement {
    pub fn is_usable_for_two_pass(&self) -> bool {
        self.input_i.is_finite()
            && self.input_tp.is_finite()
            && self.input_lra.is_finite()
            && self.input_thresh.is_finite()
            && self.target_offset.is_finite()
            && self.input_i > -99.0
    }

    /// Returns `true` if integrated loudness is within `±tolerance_lu` of target and true peak does not exceed `target_tp`.
    pub fn meets_target(&self, config: &LoudnessConfig, tolerance_lu: f64) -> bool {
        let (target_i, _, target_tp) = config.effective_targets();
        self.input_i.is_finite()
            && (self.input_i - target_i).abs() <= tolerance_lu
            && self.input_tp <= target_tp + 0.1
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SilenceInterval {
    pub start: f64,
    pub end: Option<f64>,
    pub duration: Option<f64>,
}

impl SilenceInterval {
    pub fn effective_duration(&self) -> Option<f64> {
        self.duration.or_else(|| self.end.map(|e| (e - self.start).max(0.0)))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoQualityMetrics {
    pub psnr_avg: Option<f64>,
    pub ssim_all: Option<f64>,
    pub vmaf: Option<f64>,
    #[serde(default)]
    pub xpsnr: Option<f64>,
    #[serde(default)]
    pub ssimulacra2: Option<f64>,
    #[serde(default)]
    pub ssimulacra2_min: Option<f64>,
    #[serde(default)]
    pub ssimulacra2_p5: Option<f64>,
    #[serde(default)]
    pub ssimulacra2_max: Option<f64>,
    #[serde(default)]
    pub ssimulacra2_frames: Option<usize>,
}

impl VideoQualityMetrics {
    pub fn has_any(&self) -> bool {
        self.psnr_avg.is_some()
            || self.ssim_all.is_some()
            || self.vmaf.is_some()
            || self.xpsnr.is_some()
            || self.ssimulacra2.is_some()
    }

    pub fn quality_verdict(&self) -> &'static str {
        if let Some(s2) = self.ssimulacra2 {
            if s2 >= 80.0 {
                return "Visually Transparent";
            } else if s2 >= 70.0 {
                return "High Quality";
            } else if s2 >= 50.0 {
                return "Good Quality";
            } else {
                return "Visible Compression";
            }
        }
        if let Some(vmaf) = self.vmaf {
            if vmaf >= 93.0 {
                return "Visually Transparent";
            } else if vmaf >= 85.0 {
                return "High Quality";
            } else if vmaf >= 70.0 {
                return "Good Quality";
            } else {
                return "Visible Compression";
            }
        }
        if let Some(xpsnr) = self.xpsnr {
            if xpsnr.is_infinite() || xpsnr >= 45.0 {
                return "Lossless / Transparent";
            } else if xpsnr >= 39.0 {
                return "High Quality";
            } else if xpsnr >= 33.0 {
                return "Good Quality";
            } else {
                return "Visible Compression";
            }
        }
        if let Some(ssim) = self.ssim_all {
            if ssim >= 0.985 {
                return "Visually Transparent";
            } else if ssim >= 0.96 {
                return "High Quality";
            } else if ssim >= 0.92 {
                return "Good Quality";
            } else {
                return "Visible Compression";
            }
        }
        if let Some(psnr) = self.psnr_avg {
            if psnr.is_infinite() || psnr >= 45.0 {
                return "Lossless / Transparent";
            } else if psnr >= 38.0 {
                return "High Quality";
            } else if psnr >= 32.0 {
                return "Good Quality";
            } else {
                return "Visible Compression";
            }
        }
        "Not Measured"
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaAnalysisReport {
    pub loudness: Option<LoudnessMeasurement>,
    pub silence_intervals: Vec<SilenceInterval>,
    pub quality: Option<VideoQualityMetrics>,
    pub silence_noise_db: f64,
    pub silence_min_duration: f64,
}

fn parse_ffmpeg_float(value: &serde_json::Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    let s = value.as_str()?.trim();
    match s {
        "-inf" | "-infinity" | "-Inf" => Some(f64::NEG_INFINITY),
        "inf" | "+inf" | "infinity" | "Inf" => Some(f64::INFINITY),
        _ => s.parse::<f64>().ok(),
    }
}

/// Parses FFmpeg's `loudnorm=print_format=json` block from stderr.
pub fn parse_loudnorm_json(stderr: &str) -> Option<LoudnessMeasurement> {
    // Find the last JSON object containing `"input_i"` in stderr.
    let marker = stderr.rfind("\"input_i\"")?;
    let start = stderr[..marker].rfind('{')?;
    let rel_end = stderr[start..].find('}')?;
    let json_slice = &stderr[start..=start + rel_end];
    let val: serde_json::Value = serde_json::from_str(json_slice).ok()?;

    Some(LoudnessMeasurement {
        input_i: parse_ffmpeg_float(val.get("input_i")?)?,
        input_tp: parse_ffmpeg_float(val.get("input_tp")?)?,
        input_lra: parse_ffmpeg_float(val.get("input_lra")?)?,
        input_thresh: parse_ffmpeg_float(val.get("input_thresh")?)?,
        target_offset: parse_ffmpeg_float(val.get("target_offset")?)?,
    })
}

/// Parses `silencedetect` filter log lines from FFmpeg stderr.
pub fn parse_silencedetect_stderr(stderr: &str) -> Vec<SilenceInterval> {
    let mut intervals: Vec<SilenceInterval> = Vec::new();
    let mut current_start: Option<f64> = None;

    for line in stderr.lines() {
        if let Some(idx) = line.find("silence_start:") {
            let rest = line[idx + "silence_start:".len()..].trim();
            if let Some(tok) = rest.split_whitespace().next()
                && let Ok(val) = tok.parse::<f64>()
                && let Some(prev) = current_start.replace(val)
            {
                intervals.push(SilenceInterval {
                    start: prev,
                    end: None,
                    duration: None,
                });
            }
        } else if let Some(idx) = line.find("silence_end:") {
            let rest = &line[idx + "silence_end:".len()..];
            let end_val = rest
                .split_whitespace()
                .next()
                .and_then(|t| t.parse::<f64>().ok());
            let dur_val = rest.find("silence_duration:").and_then(|di| {
                rest[di + "silence_duration:".len()..]
                    .split_whitespace()
                    .next()
                    .and_then(|t| t.parse::<f64>().ok())
            });
            if let Some(end) = end_val {
                let start = current_start
                    .take()
                    .unwrap_or_else(|| dur_val.map(|d| (end - d).max(0.0)).unwrap_or(0.0));
                intervals.push(SilenceInterval {
                    start,
                    end: Some(end),
                    duration: dur_val.or_else(|| Some((end - start).max(0.0))),
                });
            }
        }
    }

    if let Some(start) = current_start {
        intervals.push(SilenceInterval {
            start,
            end: None,
            duration: None,
        });
    }

    intervals
}

/// Parses `PSNR ... average:XX.XX` from FFmpeg stderr.
pub fn parse_psnr_stderr(stderr: &str) -> Option<f64> {
    for line in stderr.lines().rev() {
        if line.contains("PSNR")
            && let Some(idx) = line.find("average:")
        {
            let tok = line[idx + "average:".len()..].split_whitespace().next()?;
            if tok.eq_ignore_ascii_case("inf") {
                return Some(f64::INFINITY);
            }
            if let Ok(v) = tok.parse::<f64>() {
                return Some(v);
            }
        }
    }
    None
}

/// Parses `SSIM ... All:0.987654` from FFmpeg stderr.
pub fn parse_ssim_stderr(stderr: &str) -> Option<f64> {
    for line in stderr.lines().rev() {
        if line.contains("SSIM")
            && let Some(idx) = line.find("All:")
        {
            let tok = line[idx + "All:".len()..].split_whitespace().next()?;
            if let Ok(v) = tok.parse::<f64>() {
                return Some(v);
            }
        }
    }
    None
}

/// Parses `VMAF score: 94.123456` from FFmpeg stderr.
pub fn parse_vmaf_stderr(stderr: &str) -> Option<f64> {
    for line in stderr.lines().rev() {
        if let Some(idx) = line.find("VMAF score:") {
            let tok = line[idx + "VMAF score:".len()..]
                .split_whitespace()
                .next()?;
            if let Ok(v) = tok.parse::<f64>() {
                return Some(v);
            }
        }
    }
    None
}

/// Parses FFmpeg `xpsnr` summary line from stderr:
/// - YUV: `XPSNR  y: 44.12  u: 46.50  v: 47.10  (minimum: 44.12)` -> weighted `(4*y + u + v) / 6`
/// - RGB: `XPSNR  r: 45.00  g: 46.00  b: 45.50  (minimum: 45.00)` -> `(r + g + b) / 3`
/// - Lossless `inf` channels return `f64::INFINITY`.
pub fn parse_xpsnr_stderr(stderr: &str) -> Option<f64> {
    fn parse_channel(line: &str, key: &str) -> Option<f64> {
        let idx = line.find(key)?;
        let tok = line[idx + key.len()..]
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ')' || c == ',')
            .next()?;
        if tok.eq_ignore_ascii_case("inf") {
            Some(f64::INFINITY)
        } else {
            tok.parse::<f64>().ok().filter(|v| v.is_finite())
        }
    }

    for line in stderr.lines().rev() {
        if !line.contains("XPSNR") {
            continue;
        }
        if let (Some(y), Some(u), Some(v)) = (
            parse_channel(line, "y:"),
            parse_channel(line, "u:"),
            parse_channel(line, "v:"),
        ) {
            if y.is_infinite() && u.is_infinite() && v.is_infinite() {
                return Some(f64::INFINITY);
            }
            if y.is_finite() && u.is_finite() && v.is_finite() {
                return Some((4.0 * y + u + v) / 6.0);
            }
            let finite_min = [y, u, v]
                .into_iter()
                .filter(|val| val.is_finite())
                .fold(f64::INFINITY, f64::min);
            return Some(finite_min);
        }
        if let (Some(r), Some(g), Some(b)) = (
            parse_channel(line, "r:"),
            parse_channel(line, "g:"),
            parse_channel(line, "b:"),
        ) {
            if r.is_infinite() && g.is_infinite() && b.is_infinite() {
                return Some(f64::INFINITY);
            }
            if r.is_finite() && g.is_finite() && b.is_finite() {
                return Some((r + g + b) / 3.0);
            }
            let finite_min = [r, g, b]
                .into_iter()
                .filter(|val| val.is_finite())
                .fold(f64::INFINITY, f64::min);
            return Some(finite_min);
        }
        if let Some(min_v) = parse_channel(line, "minimum:") {
            return Some(min_v);
        }
    }
    None
}

/// Parses a single numeric score from `ssimulacra2_rs` stdout (e.g. `84.123456` or `Score: 84.12`).
pub fn parse_ssimulacra2_score(stdout: &str) -> Option<f64> {
    for line in stdout.lines().rev() {
        for tok in line.split_whitespace().rev() {
            let cleaned = tok.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-');
            if let Ok(v) = cleaned.parse::<f64>()
                && v.is_finite()
                && (-100.0..=100.5).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

/// Computes `(mean, min, p5, max)` across sampled SSIMULACRA2 frame scores.
pub fn summarize_ssimulacra2_scores(scores: &[f64]) -> Option<(f64, f64, f64, f64)> {
    let mut vals: Vec<f64> = scores.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let min = vals[0];
    let max = *vals.last().unwrap();
    let p5_idx = ((vals.len() as f64 * 0.05).floor() as usize).min(vals.len() - 1);
    let p5 = vals[p5_idx];
    Some((mean, min, p5, max))
}

/// Real-time playback-session ITU-R BS.1770-4 loudness readout (Momentary 400 ms,
/// Short-Term 3 s, and gated session Integrated LUFS — explicitly separate from whole-program
/// offline loudness analysis).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackLoudnessSnapshot {
    /// 400 ms K-weighted momentary loudness in LUFS (`None` when below -70 LUFS / silent).
    pub momentary_lufs: Option<f64>,
    /// 3.0 s K-weighted short-term loudness in LUFS.
    pub short_term_lufs: Option<f64>,
    /// Gated (-70 LUFS absolute, -10 LU relative) running session integrated loudness in LUFS.
    pub integrated_lufs: Option<f64>,
    /// Total audio seconds accumulated in the current playback session.
    pub session_secs: f64,
}

#[derive(Debug, Clone, Copy)]
struct BiquadState {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl BiquadState {
    fn new(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// ITU-R BS.1770-4 Stage 1 high-shelf pre-filter (+4 dB @ 1681.97 Hz) computed via bilinear transform.
    fn k_weight_shelf(sample_rate: f64) -> Self {
        let f0 = 1681.974450955533_f64;
        let g = 3.999843853973347_f64;
        let q = 0.7071752369554196_f64;
        let k = (std::f64::consts::PI * f0 / sample_rate.max(8000.0)).tan();
        let vh = 10.0_f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let b0 = (vh + vb * k / q + k * k) / a0;
        let b1 = 2.0 * (k * k - vh) / a0;
        let b2 = (vh - vb * k / q + k * k) / a0;
        let a1 = 2.0 * (k * k - 1.0) / a0;
        let a2 = (1.0 - k / q + k * k) / a0;
        Self::new(b0, b1, b2, a1, a2)
    }

    /// ITU-R BS.1770-4 Stage 2 RLB high-pass filter (38.135 Hz, Q=0.5003) computed via bilinear transform.
    fn k_weight_rlb(sample_rate: f64) -> Self {
        let f0 = 38.13547087602444_f64;
        let q = 0.5003270373238773_f64;
        let k = (std::f64::consts::PI * f0 / sample_rate.max(8000.0)).tan();
        let a0 = 1.0 + k / q + k * k;
        let b0 = 1.0 / a0;
        let b1 = -2.0 / a0;
        let b2 = 1.0 / a0;
        let a1 = 2.0 * (k * k - 1.0) / a0;
        let a2 = (1.0 - k / q + k * k) / a0;
        Self::new(b0, b1, b2, a1, a2)
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Streaming ITU-R BS.1770-4 K-weighted playback-session LUFS meter supporting arbitrary sample
/// rates, 100 ms overlapping blocks (400 ms momentary, 3 s short-term), and EBU R128 dual-gated
/// session integrated loudness.
#[derive(Debug, Clone)]
pub struct PlaybackLoudnessMeter {
    sample_rate: u32,
    channels: usize,
    block_frames: usize,
    shelf: Vec<BiquadState>,
    rlb: Vec<BiquadState>,
    acc_sq: Vec<f64>,
    acc_frames: usize,
    /// Rolling 100 ms block mean-square energies (weighted channel sum), kept up to 30 blocks (3 s).
    recent_blocks: Vec<f64>,
    /// All 400 ms overlapping block energies exceeding the -70 LUFS absolute gate for session Integrated.
    gated_blocks_400ms: Vec<f64>,
    total_blocks_100ms: u64,
}

impl PlaybackLoudnessMeter {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let sr = sample_rate.max(8000);
        let ch = channels.clamp(1, 8);
        let sr_f = sr as f64;
        Self {
            sample_rate: sr,
            channels: ch,
            block_frames: ((sr as f64) * 0.1).round().max(1.0) as usize,
            shelf: (0..ch).map(|_| BiquadState::k_weight_shelf(sr_f)).collect(),
            rlb: (0..ch).map(|_| BiquadState::k_weight_rlb(sr_f)).collect(),
            acc_sq: vec![0.0; ch],
            acc_frames: 0,
            recent_blocks: Vec::with_capacity(32),
            gated_blocks_400ms: Vec::with_capacity(256),
            total_blocks_100ms: 0,
        }
    }

    pub fn reset(&mut self) {
        for f in &mut self.shelf {
            f.reset();
        }
        for f in &mut self.rlb {
            f.reset();
        }
        self.acc_sq.fill(0.0);
        self.acc_frames = 0;
        self.recent_blocks.clear();
        self.gated_blocks_400ms.clear();
        self.total_blocks_100ms = 0;
    }

    /// Feeds interleaved `f32` PCM samples (`channels` samples per frame) into the K-weighted meter.
    pub fn feed_interleaved_f32(&mut self, samples: &[f32]) {
        if self.channels == 0 || samples.len() < self.channels {
            return;
        }
        for frame in samples.chunks_exact(self.channels) {
            for (c, &s) in frame.iter().enumerate() {
                let x = if s.is_finite() { s as f64 } else { 0.0 };
                let y = self.rlb[c].process(self.shelf[c].process(x));
                self.acc_sq[c] += y * y;
            }
            self.acc_frames += 1;
            if self.acc_frames >= self.block_frames {
                self.commit_100ms_block();
            }
        }
    }

    /// Convenience helper for pre-extracted stereo PCM buffers: computes the playback-session
    /// LUFS timeline sampled at 10 Hz (`100 ms` intervals) from interleaved `f32` samples.
    pub fn compute_timeline_from_pcm(
        samples: &[f32],
        sample_rate: u32,
        channels: usize,
    ) -> Vec<PlaybackLoudnessSnapshot> {
        let mut meter = Self::new(sample_rate, channels);
        let frames_per_block = meter.block_frames;
        let stride = frames_per_block * meter.channels;
        if stride == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(samples.len() / stride + 1);
        for chunk in samples.chunks(stride) {
            meter.feed_interleaved_f32(chunk);
            out.push(meter.snapshot());
        }
        out
    }

    fn commit_100ms_block(&mut self) {
        let denom = self.acc_frames.max(1) as f64;
        // ITU-R BS.1770-4 channel weights: L/R/C = 1.0, LFE (ch 3 in 5.1) = 0.0, Ls/Rs (ch 4..5) = 1.41
        let mut energy = 0.0;
        for (c, &sum_sq) in self.acc_sq.iter().enumerate() {
            let weight = if self.channels >= 6 {
                match c {
                    3 => 0.0,
                    4 | 5 => 1.41,
                    _ => 1.0,
                }
            } else {
                1.0
            };
            energy += weight * (sum_sq / denom);
        }
        self.acc_sq.fill(0.0);
        self.acc_frames = 0;
        self.total_blocks_100ms += 1;

        self.recent_blocks.push(energy);
        if self.recent_blocks.len() > 30 {
            self.recent_blocks.remove(0);
        }

        if self.recent_blocks.len() >= 4 {
            let start = self.recent_blocks.len() - 4;
            let mean_400ms = self.recent_blocks[start..].iter().sum::<f64>() / 4.0;
            // Absolute gate at -70 LUFS: -0.691 + 10*log10(e) > -70 => e > 10^((-70 + 0.691)/10)
            let abs_gate_energy = 10.0_f64.powf((-70.0 + 0.691) / 10.0);
            if mean_400ms > abs_gate_energy {
                // Bound memory on multi-hour sessions (~10 hours = 360,000 blocks -> ~2.8 MB)
                if self.gated_blocks_400ms.len() < 360_000 {
                    self.gated_blocks_400ms.push(mean_400ms);
                }
            }
        }
    }

    #[inline]
    fn energy_to_lufs(energy: f64) -> Option<f64> {
        if energy <= 1e-12 {
            return None;
        }
        let lufs = -0.691 + 10.0 * energy.log10();
        (lufs.is_finite() && lufs > -70.0).then_some(lufs)
    }

    pub fn snapshot(&self) -> PlaybackLoudnessSnapshot {
        let momentary_lufs = if self.recent_blocks.len() >= 4 {
            let start = self.recent_blocks.len() - 4;
            let mean = self.recent_blocks[start..].iter().sum::<f64>() / 4.0;
            Self::energy_to_lufs(mean)
        } else if !self.recent_blocks.is_empty() {
            let mean =
                self.recent_blocks.iter().sum::<f64>() / (self.recent_blocks.len() as f64);
            Self::energy_to_lufs(mean)
        } else {
            None
        };

        let short_term_lufs = if !self.recent_blocks.is_empty() {
            let mean =
                self.recent_blocks.iter().sum::<f64>() / (self.recent_blocks.len() as f64);
            Self::energy_to_lufs(mean)
        } else {
            None
        };

        let integrated_lufs = if !self.gated_blocks_400ms.is_empty() {
            let ungated_mean = self.gated_blocks_400ms.iter().sum::<f64>()
                / (self.gated_blocks_400ms.len() as f64);
            // Relative gate: -10 LU below ungated mean (i.e. energy * 0.1)
            let rel_threshold = ungated_mean * 0.1;
            let mut sum = 0.0;
            let mut count = 0usize;
            for &e in &self.gated_blocks_400ms {
                if e > rel_threshold {
                    sum += e;
                    count += 1;
                }
            }
            if count > 0 {
                Self::energy_to_lufs(sum / (count as f64))
            } else {
                None
            }
        } else {
            None
        };

        PlaybackLoudnessSnapshot {
            momentary_lufs,
            short_term_lufs,
            integrated_lufs,
            session_secs: (self.total_blocks_100ms as f64) * 0.1
                + (self.acc_frames as f64) / (self.sample_rate as f64),
        }
    }
}

/// Suggests a non-silent trim range `(start, end)` given total duration and silence intervals.
pub fn suggest_non_silent_trim(
    duration: f64,
    intervals: &[SilenceInterval],
) -> Option<(Option<f64>, Option<f64>)> {
    if duration <= 0.0 || intervals.is_empty() {
        return None;
    }
    let mut start: Option<f64> = None;
    let mut end: Option<f64> = None;

    // Leading silence starting near 0.0s
    if let Some(first) = intervals.first()
        && first.start <= 0.25
        && let Some(first_end) = first.end
        && first_end > 0.1
        && first_end < duration - 0.1
    {
        start = Some(first_end);
    }

    // Trailing silence ending near total duration (or open-ended to EOF)
    if let Some(last) = intervals.last() {
        let reaches_end = last.end.map(|e| (duration - e).abs() <= 0.35).unwrap_or(true);
        if reaches_end && last.start > start.unwrap_or(0.0) + 0.1 && last.start < duration - 0.1 {
            end = Some(last.start);
        }
    }

    if start.is_some() || end.is_some() {
        Some((start, end))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_loudnorm_json_and_builds_two_pass_filter() {
        let stderr = r#"
[Parsed_loudnorm_0 @ 0x55b8a4]
{
	"input_i" : "-18.42",
	"input_tp" : "-1.25",
	"input_lra" : "6.30",
	"input_thresh" : "-28.80",
	"output_i" : "-23.02",
	"output_tp" : "-5.80",
	"output_lra" : "6.10",
	"output_thresh" : "-33.40",
	"normalization_type" : "linear",
	"target_offset" : "0.02"
}
"#;
        let m = parse_loudnorm_json(stderr).expect("should parse loudnorm JSON");
        assert!((m.input_i - -18.42).abs() < 1e-6);
        assert!((m.input_tp - -1.25).abs() < 1e-6);
        assert!((m.input_lra - 6.30).abs() < 1e-6);
        assert!((m.target_offset - 0.02).abs() < 1e-6);
        assert!(m.is_usable_for_two_pass());

        let cfg = LoudnessConfig::for_target(LoudnessTarget::EbuR128);
        let filter = cfg.to_two_pass_filter(&m);
        assert!(filter.contains("I=-23.0"));
        assert!(filter.contains("measured_I=-18.42"));
        assert!(filter.contains("linear=true"));
    }

    #[test]
    fn parses_silencedetect_and_suggests_trim() {
        let stderr = r#"
[silencedetect @ 0x1] silence_start: 0.0
[silencedetect @ 0x1] silence_end: 1.5 | silence_duration: 1.5
[silencedetect @ 0x1] silence_start: 8.2
[silencedetect @ 0x1] silence_end: 10.0 | silence_duration: 1.8
"#;
        let intervals = parse_silencedetect_stderr(stderr);
        assert_eq!(intervals.len(), 2);
        assert!((intervals[0].start - 0.0).abs() < 1e-6);
        assert_eq!(intervals[0].end, Some(1.5));
        assert!((intervals[1].start - 8.2).abs() < 1e-6);

        let trim = suggest_non_silent_trim(10.0, &intervals).unwrap();
        assert_eq!(trim, (Some(1.5), Some(8.2)));
    }

    #[test]
    fn parses_psnr_ssim_and_vmaf() {
        let stderr = r#"
[Parsed_psnr_2 @ 0x1] PSNR y:42.15 u:46.12 v:47.00 average:43.25 min:40.12 max:48.90
[Parsed_ssim_3 @ 0x1] SSIM Y:0.985421 (18.36) U:0.991234 (20.57) V:0.992345 (21.16) All:0.987542 (19.05)
[Parsed_libvmaf_4 @ 0x1] VMAF score: 94.812345
"#;
        assert!((parse_psnr_stderr(stderr).unwrap() - 43.25).abs() < 1e-6);
        assert!((parse_ssim_stderr(stderr).unwrap() - 0.987542).abs() < 1e-6);
        assert!((parse_vmaf_stderr(stderr).unwrap() - 94.812345).abs() < 1e-6);
    }

    #[test]
    fn parses_xpsnr_and_ssimulacra2_scores() {
        let yuv_stderr = "[Parsed_xpsnr_0 @ 0x1] XPSNR  y: 42.00  u: 45.00  v: 45.00  (minimum: 42.00)\n";
        assert!((parse_xpsnr_stderr(yuv_stderr).unwrap() - 43.0).abs() < 1e-6);

        let inf_stderr = "[Parsed_xpsnr_0 @ 0x1] XPSNR  r: inf  g: inf  b: inf  (minimum: inf)\n";
        assert!(parse_xpsnr_stderr(inf_stderr).unwrap().is_infinite());

        assert!((parse_ssimulacra2_score("Score: 83.4215\n").unwrap() - 83.4215).abs() < 1e-6);
        let (mean, min, p5, max) = summarize_ssimulacra2_scores(&[72.0, 80.0, 84.0, 88.0, 91.0]).unwrap();
        assert!((mean - 83.0).abs() < 1e-6);
        assert!((min - 72.0).abs() < 1e-6);
        assert!((p5 - 72.0).abs() < 1e-6);
        assert!((max - 91.0).abs() < 1e-6);

        // Mixed inf luma + finite chroma must not mask chroma error as inf
        let mixed = "[Parsed_xpsnr_0 @ 0x1] XPSNR  y: inf  u: 44.50  v: 46.00\n";
        assert!((parse_xpsnr_stderr(mixed).unwrap() - 44.50).abs() < 1e-6);
    }

    #[test]
    fn playback_loudness_meter_measures_k_weighted_session_lufs_and_resets() {
        let sr = 48_000u32;
        let mut meter = PlaybackLoudnessMeter::new(sr, 2);
        // Feed 1 second of silence -> gated out
        let silence = vec![0.0f32; sr as usize * 2];
        meter.feed_interleaved_f32(&silence);
        let snap_silent = meter.snapshot();
        assert!(snap_silent.momentary_lufs.is_none());
        assert!(snap_silent.integrated_lufs.is_none());

        // Feed 3 seconds of stereo 1 kHz sine at -18 dBFS peak (~-21 dBFS RMS each channel;
        // dual-channel sum +3 dB -> ~-18.0 LUFS with 1 kHz K-weighting gain ~0 dB).
        let amp = 10.0_f32.powf(-18.0 / 20.0);
        let total_frames = sr as usize * 3;
        let mut tone = Vec::with_capacity(total_frames * 2);
        for i in 0..total_frames {
            let v = amp * (2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / (sr as f32)).sin();
            tone.push(v);
            tone.push(v);
        }
        meter.feed_interleaved_f32(&tone);
        let snap = meter.snapshot();
        let m = snap.momentary_lufs.expect("momentary LUFS");
        let s = snap.short_term_lufs.expect("short-term LUFS");
        let i_val = snap.integrated_lufs.expect("integrated LUFS");
        assert!((-20.5..=-16.0).contains(&m), "unexpected momentary LUFS: {m}");
        assert!((-20.5..=-16.0).contains(&s), "unexpected short-term LUFS: {s}");
        assert!((-20.5..=-16.0).contains(&i_val), "unexpected integrated LUFS: {i_val}");
        assert!((snap.session_secs - 4.0).abs() < 0.05);

        meter.reset();
        assert!(meter.snapshot().integrated_lufs.is_none());
        assert_eq!(meter.snapshot().session_secs, 0.0);
    }
}
