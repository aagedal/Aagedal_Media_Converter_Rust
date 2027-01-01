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
    #[serde(default = "crate::default_true")]
    pub two_pass: bool,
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

    /// Single-pass `loudnorm` filter clause with explicit `aresample` restoration so FFmpeg's
    /// internal 192 kHz oversampling does not inflate output audio sample rates.
    pub fn to_single_pass_filter_with_sr(&self, sample_rate: Option<u32>) -> String {
        let sr = sample_rate
            .filter(|r| (8_000..=192_000).contains(r))
            .unwrap_or(48_000);
        format!("{},aresample={sr}", self.to_single_pass_filter())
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

    /// Pass 2 linear `loudnorm` filter clause with explicit `aresample` restoration to prevent
    /// FFmpeg's internal 192 kHz sample-rate inflation.
    pub fn to_two_pass_filter_with_sr(
        &self,
        measured: &LoudnessMeasurement,
        sample_rate: Option<u32>,
    ) -> String {
        let sr = sample_rate
            .filter(|r| (8_000..=192_000).contains(r))
            .unwrap_or(48_000);
        format!("{},aresample={sr}", self.to_two_pass_filter(measured))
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

/// Single timestamped EBU R128 loudness sample for timeline charts (Swift `LoudnessTimelineView`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessTimelineSample {
    pub time_secs: f64,
    pub momentary_lufs: f64,
    #[serde(default)]
    pub short_term_lufs: Option<f64>,
}

/// Unweighted sample peak and RMS of one window of the measured audio (Swift
/// `LoudnessSample.peakDBFS`/`rmsDBFS`). `None` means silence (FFmpeg reports `-inf`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioLevelSample {
    pub time_secs: f64,
    #[serde(default)]
    pub peak_dbfs: Option<f64>,
    #[serde(default)]
    pub rms_dbfs: Option<f64>,
}

/// Measurements produced by FFmpeg's `loudnorm=print_format=json` filter,
/// optionally enriched with EBU R128 momentary/short-term timeline samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessMeasurement {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
    #[serde(default)]
    pub timeline: Vec<LoudnessTimelineSample>,
    /// Sample peak and RMS over time ("Audio levels over time"), downsampled for charts.
    #[serde(default)]
    pub levels: Vec<AudioLevelSample>,
    /// Every 100 ms reading of the pass, for report exports. Not persisted.
    #[serde(skip)]
    pub readings: Vec<LoudnessReading>,
}

/// One 100 ms reading of the loudness pass at full resolution (Swift `LoudnessSample`).
/// `None` means below the -70 LUFS gate, silence, or an incomplete window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnessReading {
    /// Start of the 100 ms window, relative to the measured audio's start.
    pub seconds: f64,
    pub momentary_lufs: Option<f64>,
    pub short_term_lufs: Option<f64>,
    pub peak_dbfs: Option<f64>,
    pub rms_dbfs: Option<f64>,
}

impl LoudnessMeasurement {
    pub fn is_usable_for_two_pass(&self) -> bool {
        self.input_i.is_finite()
            && self.input_tp.is_finite()
            && self.input_lra.is_finite()
            && self.input_thresh.is_finite()
            && self.target_offset.is_finite()
            && self.input_i > -99.0
            && self.input_i <= 0.0
            && (-99.0..=0.0).contains(&self.input_thresh)
            && (0.0..=99.0).contains(&self.input_lra)
            && (-99.0..=99.0).contains(&self.input_tp)
            && (-99.0..=99.0).contains(&self.target_offset)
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

/// Per-frame video quality score sample for timeline inspection (Swift `QualityInspectionView`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityFrameSample {
    pub frame_index: usize,
    #[serde(default)]
    pub time_secs: Option<f64>,
    #[serde(default)]
    pub psnr: Option<f64>,
    #[serde(default)]
    pub ssim: Option<f64>,
    #[serde(default)]
    pub vmaf: Option<f64>,
    #[serde(default)]
    pub ssimulacra2: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoQualityMetrics {
    pub psnr_avg: Option<f64>,
    #[serde(default)]
    pub psnr_y: Option<f64>,
    #[serde(default)]
    pub psnr_u: Option<f64>,
    #[serde(default)]
    pub psnr_v: Option<f64>,
    #[serde(default)]
    pub psnr_min: Option<f64>,
    #[serde(default)]
    pub psnr_max: Option<f64>,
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
    #[serde(default)]
    pub frame_samples: Vec<QualityFrameSample>,
    /// Comparison setup: source range, resolution policy, VMAF model and timing warnings.
    #[serde(default)]
    pub comparison: Option<crate::analytics::QualityComparison>,
}

impl VideoQualityMetrics {
    /// Adds the metrics measured in `other` to `self` (Swift "Additional Metrics" Run / Run
    /// All append to the existing results instead of replacing them). Values present in
    /// `other` win; per-frame samples are merged by frame index.
    pub fn merge_from(&mut self, other: VideoQualityMetrics) {
        fn take<T>(dst: &mut Option<T>, src: Option<T>) {
            if src.is_some() {
                *dst = src;
            }
        }
        let had_psnr = other.psnr_avg.is_some();
        take(&mut self.psnr_avg, other.psnr_avg);
        if had_psnr {
            self.psnr_y = other.psnr_y;
            self.psnr_u = other.psnr_u;
            self.psnr_v = other.psnr_v;
            self.psnr_min = other.psnr_min;
            self.psnr_max = other.psnr_max;
        }
        take(&mut self.ssim_all, other.ssim_all);
        take(&mut self.vmaf, other.vmaf);
        take(&mut self.xpsnr, other.xpsnr);
        if other.ssimulacra2.is_some() {
            self.ssimulacra2 = other.ssimulacra2;
            self.ssimulacra2_min = other.ssimulacra2_min;
            self.ssimulacra2_p5 = other.ssimulacra2_p5;
            self.ssimulacra2_max = other.ssimulacra2_max;
            self.ssimulacra2_frames = other.ssimulacra2_frames;
        }

        if !other.frame_samples.is_empty() {
            let mut by_frame: std::collections::BTreeMap<usize, QualityFrameSample> = self
                .frame_samples
                .drain(..)
                .map(|s| (s.frame_index, s))
                .collect();
            for s in other.frame_samples {
                let entry = by_frame.entry(s.frame_index).or_insert(QualityFrameSample {
                    frame_index: s.frame_index,
                    time_secs: s.time_secs,
                    psnr: None,
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                });
                if entry.time_secs.is_none() {
                    entry.time_secs = s.time_secs;
                }
                take(&mut entry.psnr, s.psnr);
                take(&mut entry.ssim, s.ssim);
                take(&mut entry.vmaf, s.vmaf);
                take(&mut entry.ssimulacra2, s.ssimulacra2);
            }
            self.frame_samples = by_frame.into_values().collect();
        }

        match (&mut self.comparison, other.comparison) {
            (Some(mine), Some(theirs)) => {
                if theirs.vmaf_model.is_some() {
                    mine.vmaf_model = theirs.vmaf_model;
                }
                for w in theirs.warnings {
                    if !mine.warnings.contains(&w) {
                        mine.warnings.push(w);
                    }
                }
            }
            (mine @ None, Some(theirs)) => *mine = Some(theirs),
            _ => {}
        }
    }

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
        timeline: Vec::new(),
        levels: Vec::new(),
        readings: Vec::new(),
    })
}

/// Parses `astats=metadata=1:reset=1` frames printed by `ametadata=print` to the log
/// (`frame:N pts:P pts_time:T` followed by `lavfi.astats.Overall.Peak_level=…` and
/// `RMS_level=…` lines) into per-window levels, then downsamples them to `max_points`.
pub fn parse_astats_level_log(stderr: &str, max_points: usize) -> Vec<AudioLevelSample> {
    downsample_audio_levels(&astats_level_windows(stderr), max_points)
}

/// Pairs the ebur128 frame log (`t: … M:… S:…`, one line per 100 ms frame) with the astats
/// level frames of the same pass, in order, into full-resolution readings. Momentary and
/// short-term values at or below -70 LUFS become `None`, as in Swift.
pub fn parse_loudness_readings(stderr: &str) -> Vec<LoudnessReading> {
    let gated = |v: Option<f64>| v.filter(|v| *v > -70.0);
    let loudness: Vec<(Option<f64>, Option<f64>)> = stderr
        .lines()
        .filter(|line| line.contains("TARGET:") && line.contains(" t:"))
        .map(|line| (gated(extract_ebur128_field(line, "M:")), gated(extract_ebur128_field(line, "S:"))))
        .collect();
    astats_level_windows(stderr)
        .into_iter()
        .enumerate()
        .map(|(i, level)| {
            let (momentary_lufs, short_term_lufs) = loudness.get(i).copied().unwrap_or((None, None));
            LoudnessReading {
                seconds: level.time_secs,
                momentary_lufs,
                short_term_lufs,
                peak_dbfs: level.peak_dbfs,
                rms_dbfs: level.rms_dbfs,
            }
        })
        .collect()
}

fn astats_level_windows(stderr: &str) -> Vec<AudioLevelSample> {
    fn value_after(line: &str, key: &str) -> Option<f64> {
        let idx = line.find(key)?;
        let tok = line[idx + key.len()..].split_whitespace().next()?;
        tok.parse::<f64>().ok().filter(|v| v.is_finite())
    }
    let mut raw: Vec<AudioLevelSample> = Vec::new();
    let mut current: Option<AudioLevelSample> = None;
    for line in stderr.lines() {
        if line.contains("frame:") && line.contains("pts_time:") {
            raw.extend(current.take());
            current = value_after(line, "pts_time:")
                .filter(|t| *t >= 0.0)
                .map(|time_secs| AudioLevelSample { time_secs, peak_dbfs: None, rms_dbfs: None });
        } else if let Some(sample) = current.as_mut() {
            if line.contains("lavfi.astats.Overall.Peak_level=") {
                sample.peak_dbfs = value_after(line, "lavfi.astats.Overall.Peak_level=");
            } else if line.contains("lavfi.astats.Overall.RMS_level=") {
                sample.rms_dbfs = value_after(line, "lavfi.astats.Overall.RMS_level=");
            }
        }
    }
    raw.extend(current);
    raw
}

/// Reduces level samples to at most `max_points` buckets: the loudest sample peak and the
/// energy mean RMS of each bucket, so short overs stay visible and RMS stays a true average.
pub fn downsample_audio_levels(samples: &[AudioLevelSample], max_points: usize) -> Vec<AudioLevelSample> {
    if samples.len() <= max_points || max_points == 0 {
        return samples.to_vec();
    }
    let chunk = samples.len().div_ceil(max_points);
    samples
        .chunks(chunk)
        .map(|slice| {
            let peak_dbfs = slice.iter().filter_map(|s| s.peak_dbfs).reduce(f64::max);
            let energy: f64 = slice
                .iter()
                .map(|s| s.rms_dbfs.map_or(0.0, |db| 10f64.powf(db / 10.0)))
                .sum::<f64>()
                / slice.len() as f64;
            AudioLevelSample {
                time_secs: slice[0].time_secs,
                peak_dbfs,
                rms_dbfs: (energy > 0.0).then(|| 10.0 * energy.log10()),
            }
        })
        .collect()
}

/// Parses FFmpeg `ebur128` per-frame log lines (`t: 1.3 ... M:-18.4 S:-19.2`) into timeline samples.
pub fn parse_ebur128_timeline_stderr(stderr: &str) -> Vec<LoudnessTimelineSample> {
    let mut raw = Vec::new();
    for line in stderr.lines() {
        if !line.contains("TARGET:") && !line.contains("LUFS") {
            continue;
        }
        let Some(t_idx) = line.find("t:") else {
            continue;
        };
        let t_tok = line[t_idx + 2..].split_whitespace().next().unwrap_or("");
        let Ok(time_secs) = t_tok.parse::<f64>() else {
            continue;
        };
        if !time_secs.is_finite() || time_secs < 0.0 {
            continue;
        }
        let m_val = extract_ebur128_field(line, "M:");
        let s_val = extract_ebur128_field(line, "S:");
        if let Some(momentary_lufs) = m_val {
            raw.push(LoudnessTimelineSample {
                time_secs,
                momentary_lufs: momentary_lufs.clamp(-70.0, 0.0),
                short_term_lufs: s_val.map(|v| v.clamp(-70.0, 0.0)),
            });
        }
    }
    downsample_loudness_timeline(&raw, 240)
}

fn extract_ebur128_field(line: &str, key: &str) -> Option<f64> {
    let idx = line.find(key)?;
    let rest = line[idx + key.len()..].trim_start();
    let tok = rest.split_whitespace().next()?;
    let v = tok.parse::<f64>().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

/// Downsamples an EBU R128 loudness timeline to at most `max_points` buckets while preserving
/// peak momentary loudness inside each bucket.
pub fn downsample_loudness_timeline(
    samples: &[LoudnessTimelineSample],
    max_points: usize,
) -> Vec<LoudnessTimelineSample> {
    if samples.len() <= max_points || max_points == 0 {
        return samples.to_vec();
    }
    let chunk = samples.len().div_ceil(max_points);
    let mut out = Vec::with_capacity(max_points);
    for slice in samples.chunks(chunk) {
        let mut best_m = f64::NEG_INFINITY;
        let mut sum_s = 0.0;
        let mut count_s = 0usize;
        for s in slice {
            if s.momentary_lufs > best_m {
                best_m = s.momentary_lufs;
            }
            if let Some(st) = s.short_term_lufs {
                sum_s += st;
                count_s += 1;
            }
        }
        let mid = &slice[slice.len() / 2];
        out.push(LoudnessTimelineSample {
            time_secs: mid.time_secs,
            momentary_lufs: if best_m.is_finite() { best_m } else { -70.0 },
            short_term_lufs: if count_s > 0 {
                Some(sum_s / count_s as f64)
            } else {
                None
            },
        });
    }
    out
}

/// Parses FFmpeg `psnr=stats_file=...` output lines (`n:1 mse_avg:... psnr_avg:42.15 ...`).
pub fn parse_psnr_stats_file(contents: &str) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    for line in contents.lines() {
        let mut frame_n: Option<usize> = None;
        let mut psnr_val: Option<f64> = None;
        for tok in line.split_whitespace() {
            if let Some(v) = tok.strip_prefix("n:") {
                frame_n = v.parse::<usize>().ok();
            } else if let Some(v) = tok.strip_prefix("psnr_avg:") {
                psnr_val = if v.eq_ignore_ascii_case("inf") {
                    Some(100.0)
                } else {
                    v.parse::<f64>().ok().filter(|x| x.is_finite())
                };
            }
        }
        if let (Some(n), Some(p)) = (frame_n, psnr_val) {
            out.push((n.saturating_sub(1), p));
        }
    }
    out
}

/// Parses FFmpeg `ssim=stats_file=...` output lines (`n:1 Y:... All:0.991234 (...)`).
pub fn parse_ssim_stats_file(contents: &str) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    for line in contents.lines() {
        let mut frame_n: Option<usize> = None;
        let mut ssim_val: Option<f64> = None;
        for tok in line.split_whitespace() {
            if let Some(v) = tok.strip_prefix("n:") {
                frame_n = v.parse::<usize>().ok();
            } else if let Some(v) = tok.strip_prefix("All:") {
                ssim_val = v.parse::<f64>().ok().filter(|x| x.is_finite());
            }
        }
        if let (Some(n), Some(s)) = (frame_n, ssim_val) {
            out.push((n.saturating_sub(1), s.clamp(0.0, 1.0)));
        }
    }
    out
}

/// Parses FFmpeg `libvmaf=log_fmt=json:log_path=...` per-frame VMAF scores.
pub fn parse_vmaf_json_frames(contents: &str) -> Vec<(usize, f64)> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(contents) else {
        return Vec::new();
    };
    let Some(frames) = val.get("frames").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(frames.len());
    for (idx, f) in frames.iter().enumerate() {
        let frame_num = f
            .get("frameNum")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .unwrap_or(idx);
        let score = f
            .get("metrics")
            .and_then(|m| m.get("vmaf"))
            .and_then(|v| v.as_f64())
            .filter(|x| x.is_finite());
        if let Some(v) = score {
            out.push((frame_num, v.clamp(0.0, 100.0)));
        }
    }
    out
}

/// Downsamples per-frame quality samples to at most `max_points`, preserving the **minimum**
/// (worst) score per bucket so compression dips stay clearly visible in charts.
pub fn downsample_quality_frames(
    samples: &[QualityFrameSample],
    max_points: usize,
) -> Vec<QualityFrameSample> {
    if samples.len() <= max_points || max_points == 0 {
        return samples.to_vec();
    }
    let chunk = samples.len().div_ceil(max_points);
    let mut out = Vec::with_capacity(max_points);
    for slice in samples.chunks(chunk) {
        let mid = &slice[slice.len() / 2];
        let min_opt = |f: fn(&QualityFrameSample) -> Option<f64>| {
            slice
                .iter()
                .filter_map(f)
                .reduce(f64::min)
        };
        out.push(QualityFrameSample {
            frame_index: mid.frame_index,
            time_secs: mid.time_secs,
            psnr: min_opt(|s| s.psnr),
            ssim: min_opt(|s| s.ssim),
            vmaf: min_opt(|s| s.vmaf),
            ssimulacra2: min_opt(|s| s.ssimulacra2),
        });
    }
    out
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

/// Detailed PSNR breakdown parsed from FFmpeg's `PSNR y:... u:... v:... average:... min:... max:...` summary line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PsnrSummary {
    pub avg: Option<f64>,
    pub y: Option<f64>,
    pub u: Option<f64>,
    pub v: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// Parses full PSNR breakdown (`y`, `u`, `v`, `average`, `min`, `max`) from FFmpeg stderr.
pub fn parse_psnr_details_stderr(stderr: &str) -> PsnrSummary {
    let parse_tok = |line: &str, key: &str| -> Option<f64> {
        for tok in line.split_whitespace() {
            if let Some(val) = tok.strip_prefix(key) {
                if val.eq_ignore_ascii_case("inf") {
                    return Some(f64::INFINITY);
                }
                if let Ok(v) = val.parse::<f64>()
                    && v.is_finite()
                {
                    return Some(v);
                }
            }
        }
        None
    };
    for line in stderr.lines().rev() {
        if line.contains("PSNR") && line.contains("average:") {
            return PsnrSummary {
                avg: parse_tok(line, "average:"),
                y: parse_tok(line, "y:"),
                u: parse_tok(line, "u:"),
                v: parse_tok(line, "v:"),
                min: parse_tok(line, "min:"),
                max: parse_tok(line, "max:"),
            };
        }
    }
    PsnrSummary::default()
}

/// Parses `PSNR ... average:XX.XX` from FFmpeg stderr.
pub fn parse_psnr_stderr(stderr: &str) -> Option<f64> {
    parse_psnr_details_stderr(stderr).avg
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

    #[test]
    fn parses_ebur128_timeline_and_per_frame_quality_stats() {
        let ebu = "\
[Parsed_ebur128_0 @ 0x1] t: 0.40000 TARGET:-23 LUFS    M:-22.5 S:-23.0     I:-22.5 LUFS       LRA:  0.0 LU\n\
[Parsed_ebur128_0 @ 0x1] t: 0.80000 TARGET:-23 LUFS    M:-18.2 S:-20.1     I:-20.3 LUFS       LRA:  1.4 LU\n";
        let samples = parse_ebur128_timeline_stderr(ebu);
        assert_eq!(samples.len(), 2);
        assert!((samples[0].time_secs - 0.4).abs() < 1e-6);
        assert!((samples[0].momentary_lufs - (-22.5)).abs() < 1e-6);
        assert!((samples[1].short_term_lufs.unwrap() - (-20.1)).abs() < 1e-6);

        let psnr_stats = "n:1 mse_avg:3.21 psnr_avg:43.07 psnr_y:42.5\nn:2 mse_avg:0.00 psnr_avg:inf\n";
        let psnr = parse_psnr_stats_file(psnr_stats);
        assert_eq!(psnr.len(), 2);
        assert_eq!(psnr[0].0, 0);
        assert!((psnr[0].1 - 43.07).abs() < 1e-6);
        assert_eq!(psnr[1], (1, 100.0));

        let ssim_stats = "n:1 Y:0.992 U:0.995 V:0.994 All:0.993000 (21.55)\n";
        let ssim = parse_ssim_stats_file(ssim_stats);
        assert_eq!(ssim.len(), 1);
        assert!((ssim[0].1 - 0.993).abs() < 1e-6);

        let vmaf_json = r#"{"frames":[{"frameNum":0,"metrics":{"vmaf":94.5}},{"frameNum":1,"metrics":{"vmaf":88.2}}]}"#;
        let vmaf = parse_vmaf_json_frames(vmaf_json);
        assert_eq!(vmaf.len(), 2);
        assert!((vmaf[1].1 - 88.2).abs() < 1e-6);
    }

    #[test]
    fn loudness_readings_pair_ebur128_frames_with_levels() {
        let log = "\
[Parsed_ebur128_2 @ 0x1] t: 0.0999773  TARGET:-23 LUFS    M:-120.7 S:-120.7     I: -70.0 LUFS
[Parsed_ametadata_4 @ 0x2] frame:0    pts:0       pts_time:0
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-6.000000
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-9.000000
[Parsed_ebur128_2 @ 0x1] t: 0.199977   TARGET:-23 LUFS    M:-18.5 S:-69.0     I: -18.5 LUFS
[Parsed_ametadata_4 @ 0x2] frame:1    pts:4800    pts_time:0.1
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-5.000000
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-8.000000
[Parsed_ametadata_4 @ 0x2] frame:2    pts:9600    pts_time:0.2
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-inf
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-inf
";
        let readings = parse_loudness_readings(log);
        assert_eq!(readings.len(), 3);
        assert_eq!(readings[0].momentary_lufs, None, "below the gate");
        assert_eq!(readings[0].peak_dbfs, Some(-6.0));
        assert_eq!(readings[1].seconds, 0.1);
        assert_eq!(readings[1].momentary_lufs, Some(-18.5));
        assert_eq!(readings[1].short_term_lufs, Some(-69.0));
        assert_eq!(readings[2].momentary_lufs, None, "partial last frame has no ebur128 line");
        assert_eq!(readings[2].rms_dbfs, None);
    }

    #[test]
    fn astats_level_log_parses_windows_and_downsamples_by_energy() {
        let log = "\
[Parsed_ebur128_2 @ 0x1] t: 0.0999773  TARGET:-23 LUFS    M:-120.7 S:-120.7
[Parsed_ametadata_4 @ 0x2] frame:0    pts:0       pts_time:0
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-6.000000
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-9.000000
[Parsed_ametadata_4 @ 0x2] frame:1    pts:4800    pts_time:0.1
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-inf
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-inf
size=N/A time=00:00:00.20\r[Parsed_ametadata_4 @ 0x2] frame:2    pts:9600    pts_time:0.2
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.Peak_level=-1.500000
[Parsed_ametadata_4 @ 0x2] lavfi.astats.Overall.RMS_level=-12.000000
";
        let all = parse_astats_level_log(log, 100);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], AudioLevelSample { time_secs: 0.0, peak_dbfs: Some(-6.0), rms_dbfs: Some(-9.0) });
        assert_eq!(all[1], AudioLevelSample { time_secs: 0.1, peak_dbfs: None, rms_dbfs: None });
        assert_eq!(all[2].peak_dbfs, Some(-1.5));

        // Two buckets: [0, 1] and [2]. The silent window counts as zero energy.
        let reduced = parse_astats_level_log(log, 2);
        assert_eq!(reduced.len(), 2);
        assert_eq!(reduced[0].time_secs, 0.0);
        assert_eq!(reduced[0].peak_dbfs, Some(-6.0));
        let rms = reduced[0].rms_dbfs.unwrap();
        assert!((rms - (-9.0 - 10.0 * 2f64.log10())).abs() < 1e-9, "rms {rms}");
        assert_eq!(reduced[1].rms_dbfs, Some(-12.0));

        let silent = downsample_audio_levels(&vec![all[1].clone(); 4], 2);
        assert!(silent.iter().all(|s| s.peak_dbfs.is_none() && s.rms_dbfs.is_none()));
    }
}
