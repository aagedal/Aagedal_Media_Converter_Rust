use crate::loudness::{LoudnessMeasurement, SilenceInterval, VideoQualityMetrics};
use crate::metadata::{format_bitrate, format_duration, format_timecode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Single time bucket in a bitrate profile (ported from Swift `BitrateAnalysisService.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BitrateBucket {
    pub start_secs: f64,
    pub duration_secs: f64,
    pub bitrate_bps: u64,
    pub keyframe_count: u32,
}

/// Complete bitrate analysis report over time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BitrateAnalysisReport {
    pub duration_secs: f64,
    pub average_bps: u64,
    pub min_bps: u64,
    pub max_bps: u64,
    pub total_packets: usize,
    pub total_keyframes: usize,
    pub average_gop_secs: Option<f64>,
    pub buckets: Vec<BitrateBucket>,
    /// Sum of all packet sizes in bytes.
    #[serde(default)]
    pub total_bytes: u64,
    /// Averaging window the buckets were built with, in seconds.
    #[serde(default)]
    pub window_secs: f64,
    /// Packets in presentation order, relative to the first presented packet. Kept in memory
    /// so the averaging window can change without rescanning; not exported.
    #[serde(skip)]
    pub packets: Vec<BitratePacket>,
}

/// One demuxed packet (Swift `BitratePacket`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BitratePacket {
    pub secs: f64,
    pub bytes: u64,
    pub keyframe: bool,
}

/// Averaging windows offered by the bitrate chart (Swift `BitrateTimeline.windowChoices`).
pub const BITRATE_WINDOW_CHOICES: [f64; 7] = [0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0];

/// Hard cap on buckets, whatever window is asked for.
const MAX_BITRATE_BUCKETS: f64 = 20_000.0;

impl BitrateAnalysisReport {
    /// Builds a report from packets with absolute presentation times. `end_secs` is the latest
    /// packet end (`pts + duration`) when the demuxer reports durations. Times are rebased to
    /// the first presented packet, so a trimmed encode starts at zero like its source does.
    pub fn from_packets(
        mut packets: Vec<BitratePacket>,
        end_secs: Option<f64>,
        window_secs: f64,
    ) -> Option<Self> {
        packets.retain(|p| p.secs.is_finite());
        if packets.is_empty() {
            return None;
        }
        packets.sort_by(|a, b| a.secs.total_cmp(&b.secs));
        let origin = packets[0].secs;
        for p in &mut packets {
            p.secs -= origin;
        }
        let last_start = packets.last().map(|p| p.secs).unwrap_or(0.0);
        let mut duration = end_secs
            .filter(|e| e.is_finite())
            .map(|e| e - origin)
            .unwrap_or(0.0);
        if duration <= last_start {
            // Packets without durations: extend by the mean packet interval.
            duration = last_start
                + if packets.len() > 1 {
                    last_start / (packets.len() - 1) as f64
                } else {
                    1.0
                };
        }
        let total_bytes = packets.iter().fold(0u64, |acc, p| acc.saturating_add(p.bytes));
        let keyframe_times: Vec<f64> =
            packets.iter().filter(|p| p.keyframe).map(|p| p.secs).collect();
        let average_gop_secs = match (keyframe_times.first(), keyframe_times.last()) {
            (Some(first), Some(last)) if keyframe_times.len() >= 2 && last > first => {
                Some((last - first) / (keyframe_times.len() - 1) as f64)
            }
            _ => None,
        };
        let mut report = Self {
            duration_secs: duration,
            average_bps: ((total_bytes as f64 * 8.0) / duration).round() as u64,
            total_packets: packets.len(),
            total_keyframes: keyframe_times.len(),
            average_gop_secs,
            total_bytes,
            packets,
            ..Default::default()
        };
        report.set_window(window_secs);
        Some(report)
    }

    /// Rebuilds the buckets, peak and lowest window for a new averaging window. Each packet's
    /// bytes go to the window holding its presentation time; the last window is divided by
    /// its real length so a short tail is not under-reported (Swift `windows(size:)`).
    /// Does nothing when the packets are not in memory (e.g. a report loaded from JSON).
    pub fn set_window(&mut self, window_secs: f64) {
        if self.packets.is_empty() || self.duration_secs.is_nan() || self.duration_secs <= 0.0 {
            return;
        }
        let duration = self.duration_secs;
        let mut size = if window_secs.is_finite() && window_secs > 0.0 {
            window_secs
        } else {
            automatic_bitrate_window(duration)
        };
        size = size.max(duration / MAX_BITRATE_BUCKETS);
        // The duration comes from rounded ffprobe times, so a clip of exactly N windows can
        // come out a hair longer; don't let that add an empty last window.
        let count = ((duration / size - 1e-9).ceil() as usize).max(1);
        let mut bytes = vec![0u64; count];
        let mut keys = vec![0u32; count];
        for p in &self.packets {
            let idx = ((p.secs / size).floor().max(0.0) as usize).min(count - 1);
            bytes[idx] = bytes[idx].saturating_add(p.bytes);
            if p.keyframe {
                keys[idx] = keys[idx].saturating_add(1);
            }
        }
        self.buckets = (0..count)
            .filter_map(|i| {
                let start = i as f64 * size;
                let length = size.min(duration - start);
                (length > 0.0).then(|| BitrateBucket {
                    start_secs: start,
                    duration_secs: length,
                    bitrate_bps: ((bytes[i] as f64 * 8.0) / length).round() as u64,
                    keyframe_count: keys[i],
                })
            })
            .collect();
        self.max_bps = self.buckets.iter().map(|b| b.bitrate_bps).max().unwrap_or(0);
        self.min_bps = self.buckets.iter().map(|b| b.bitrate_bps).min().unwrap_or(0);
        self.window_secs = size;
    }

    /// Bitrate of the window holding `secs`, or `None` past the end of the stream.
    pub fn bitrate_at(&self, secs: f64) -> Option<u64> {
        if !secs.is_finite() || secs < 0.0 || secs >= self.duration_secs {
            return None;
        }
        self.buckets
            .iter()
            .rev()
            .find(|b| b.start_secs <= secs)
            .map(|b| b.bitrate_bps)
    }

    /// Mean spacing between keyframes, or "Every frame" for intra-only streams
    /// (Swift `keyframeIntervalDescription`).
    pub fn keyframe_interval_label(&self) -> String {
        if self.total_keyframes < 2 {
            return "—".to_string();
        }
        if self.total_keyframes == self.total_packets {
            return "Every frame".to_string();
        }
        self.average_gop_secs
            .map(|g| format!("{g:.2} s"))
            .unwrap_or_else(|| "—".to_string())
    }
}

/// The offered windows that keep the chart at or below 4,000 points
/// (Swift `BitrateTimeline.windowChoices(duration:)`).
pub fn bitrate_window_choices(duration_secs: f64) -> Vec<f64> {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return BITRATE_WINDOW_CHOICES.to_vec();
    }
    let allowed: Vec<f64> = BITRATE_WINDOW_CHOICES
        .iter()
        .copied()
        .filter(|w| duration_secs / w <= 4_000.0)
        .collect();
    if allowed.is_empty() {
        vec![BITRATE_WINDOW_CHOICES[BITRATE_WINDOW_CHOICES.len() - 1]]
    } else {
        allowed
    }
}

/// The smallest offered window that keeps the chart at or below 1,000 points
/// (Swift `BitrateTimeline.automaticWindow(duration:)`).
pub fn automatic_bitrate_window(duration_secs: f64) -> f64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return 1.0;
    }
    BITRATE_WINDOW_CHOICES
        .iter()
        .copied()
        .find(|w| duration_secs / w <= 1_000.0)
        .unwrap_or_else(|| (duration_secs / 1_000.0).ceil())
}

/// Parses `ffprobe -v error -select_streams v:0 -show_packets -show_entries packet=pts_time,dts_time,size,flags -of json`
/// output into a time-bucketed bitrate profile.
pub fn parse_bitrate_packets_json(
    json_stdout: &str,
    bucket_secs: f64,
) -> Option<BitrateAnalysisReport> {
    let val: Value = serde_json::from_str(json_stdout).ok()?;
    let packets = val.get("packets")?.as_array()?;
    if packets.is_empty() {
        return None;
    }

    let bucket_w = bucket_secs.clamp(0.25, 10.0);
    let mut parsed: Vec<(f64, u64, bool)> = Vec::with_capacity(packets.len());
    let mut min_t = f64::INFINITY;
    let mut max_t = f64::NEG_INFINITY;
    let mut keyframe_times: Vec<f64> = Vec::new();

    for pkt in packets {
        let size = pkt
            .get("size")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .unwrap_or(0);
        let time = pkt
            .get("pts_time")
            .or_else(|| pkt.get("dts_time"))
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
            })
            .filter(|t| t.is_finite() && *t >= 0.0);
        let Some(t) = time else {
            continue;
        };
        let is_key = pkt
            .get("flags")
            .and_then(Value::as_str)
            .is_some_and(|f| f.contains('K'));
        if t < min_t {
            min_t = t;
        }
        if t > max_t {
            max_t = t;
        }
        if is_key {
            keyframe_times.push(t);
        }
        parsed.push((t, size, is_key));
    }

    if parsed.is_empty() {
        return None;
    }

    // Preserve non-zero broadcast PTS origins (e.g. TS/MXF starting at 10:00:00)
    // and widen bucket width when duration exceeds 3,600 buckets so long clips
    // do not pile all trailing packets into the last bucket.
    let origin = min_t;
    let duration = (max_t - origin).max(bucket_w);
    const MAX_BUCKETS: usize = 3_600;
    let effective_bucket_w = if (duration / bucket_w).ceil() as usize > MAX_BUCKETS {
        duration / MAX_BUCKETS as f64
    } else {
        bucket_w
    };
    let bucket_count = ((duration / effective_bucket_w).ceil() as usize).clamp(1, MAX_BUCKETS);
    let mut bucket_bytes = vec![0u64; bucket_count];
    let mut bucket_keys = vec![0u32; bucket_count];
    let mut total_bytes: u64 = 0;

    for (t, bytes, is_key) in &parsed {
        total_bytes = total_bytes.saturating_add(*bytes);
        let idx = (((*t - origin) / effective_bucket_w).floor() as usize).min(bucket_count - 1);
        bucket_bytes[idx] = bucket_bytes[idx].saturating_add(*bytes);
        if *is_key {
            bucket_keys[idx] = bucket_keys[idx].saturating_add(1);
        }
    }

    let mut buckets = Vec::with_capacity(bucket_count);
    let mut min_bps = u64::MAX;
    let mut max_bps = 0u64;
    for i in 0..bucket_count {
        let start = origin + i as f64 * effective_bucket_w;
        let span = if i + 1 == bucket_count {
            (duration - i as f64 * effective_bucket_w)
                .max(0.1)
                .min(effective_bucket_w)
        } else {
            effective_bucket_w
        };
        let bps = ((bucket_bytes[i] as f64 * 8.0) / span).round() as u64;
        if bps < min_bps {
            min_bps = bps;
        }
        if bps > max_bps {
            max_bps = bps;
        }
        buckets.push(BitrateBucket {
            start_secs: start,
            duration_secs: span,
            bitrate_bps: bps,
            keyframe_count: bucket_keys[i],
        });
    }

    keyframe_times.sort_by(|a, b| a.total_cmp(b));
    let average_gop_secs = if keyframe_times.len() >= 2 {
        let total_span = keyframe_times.last().unwrap() - keyframe_times.first().unwrap();
        Some(total_span / (keyframe_times.len() - 1) as f64)
    } else {
        None
    };

    let average_bps = ((total_bytes as f64 * 8.0) / duration).round() as u64;
    Some(BitrateAnalysisReport {
        duration_secs: duration,
        average_bps,
        min_bps: if min_bps == u64::MAX { 0 } else { min_bps },
        max_bps,
        total_packets: parsed.len(),
        total_keyframes: keyframe_times.len(),
        average_gop_secs,
        buckets,
        total_bytes,
        window_secs: effective_bucket_w,
        packets: Vec::new(),
    })
}

/// Windowed audio peak & RMS summary (ported from Swift `AudioPeakAnalysisService.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPeakSample {
    pub time_secs: f64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
}

/// Contiguous interval where audio peak met or exceeded the clip threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPeakInterval {
    pub start_secs: f64,
    pub end_secs: f64,
    pub max_peak_dbfs: f64,
}

impl AudioPeakInterval {
    pub fn duration_secs(&self) -> f64 {
        (self.end_secs - self.start_secs).max(0.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioPeakReport {
    pub max_peak_dbfs: f64,
    pub mean_rms_dbfs: f64,
    pub clipped_windows: usize,
    pub clip_threshold_dbfs: f64,
    pub samples: Vec<AudioPeakSample>,
    /// Contiguous clipped peak intervals (where peak >= `clip_threshold_dbfs`).
    #[serde(default)]
    pub clipped_intervals: Vec<AudioPeakInterval>,
    /// Mean left-channel RMS level (dBFS) for stereo/multi-channel tracks.
    #[serde(default)]
    pub left_rms_dbfs: Option<f64>,
    /// Mean right-channel RMS level (dBFS) for stereo/multi-channel tracks.
    #[serde(default)]
    pub right_rms_dbfs: Option<f64>,
    /// L/R channel balance delta (`right_rms_dbfs - left_rms_dbfs`, in dB).
    #[serde(default)]
    pub channel_balance_db: Option<f64>,
    /// Whole-track peak and RMS per channel (Swift "Channel levels").
    #[serde(default)]
    pub channels: Vec<AudioChannelLevel>,
    /// Loudest minus quietest channel RMS, in dB; `None` for one channel or all-silent audio
    /// (Swift `imbalanceDB`, "maximum_minus_minimum_channel_rms").
    #[serde(default)]
    pub imbalance_db: Option<f64>,
    /// Sample rate of the analyzed audio, read from the window timestamps.
    #[serde(default)]
    pub sample_rate: Option<u32>,
    /// Estimated true peaks from a 4× oversampled pass, when requested.
    #[serde(default)]
    pub true_peak: Option<AudioTruePeakResult>,
    /// Windows at or above the threshold, per channel, merged when adjacent (Swift
    /// `AudioPeakAnalysisResult.intervals`).
    #[serde(default)]
    pub channel_intervals: Vec<AudioChannelPeakInterval>,
    /// End of the last analysis window, in seconds.
    #[serde(default)]
    pub duration_secs: Option<f64>,
    /// Samples per analysis window (per channel).
    #[serde(default)]
    pub window_samples: Option<usize>,
    /// Samples per channel across all windows, when every window reported its count.
    #[serde(default)]
    pub source_samples: Option<u64>,
}

/// A run of analysis windows where one channel's peak met the threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioChannelPeakInterval {
    /// 1-based channel number in the analyzed program.
    pub channel: usize,
    pub start_secs: f64,
    /// End of the last window in the run.
    pub end_secs: f64,
    pub peak_dbfs: f64,
}

/// Whole-track levels of one channel (Swift `AudioPeakAnalysisResult.channels`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioChannelLevel {
    /// 1-based channel number in the analyzed program.
    pub channel: usize,
    /// Highest window sample peak.
    pub peak_dbfs: f64,
    /// Energy mean of the windowed RMS levels.
    pub rms_dbfs: f64,
}

/// Estimated true peaks from a 4× oversampled pass (Swift `AudioTruePeakResult`). Not a
/// certified BS.1770 true-peak meter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioTruePeakResult {
    pub threshold_dbtp: f64,
    pub max_dbtp: f64,
    pub measurement_sample_rate: u32,
    /// Per channel, in channel order.
    pub channel_peaks_dbtp: Vec<f64>,
    /// Windows at or above the threshold, merged into intervals.
    pub intervals: Vec<AudioPeakInterval>,
    /// Per-channel runs at or above the threshold (peaks in dBTP).
    #[serde(default)]
    pub channel_intervals: Vec<AudioChannelPeakInterval>,
    /// Source samples per analysis window.
    #[serde(default)]
    pub window_source_samples: Option<usize>,
}

impl AudioTruePeakResult {
    /// Builds the result from the oversampled pass, parsed with the dBTP threshold.
    pub fn from_oversampled(report: &AudioPeakReport, threshold_dbtp: f64, measurement_sample_rate: u32) -> Self {
        Self {
            threshold_dbtp,
            max_dbtp: report.max_peak_dbfs,
            measurement_sample_rate,
            channel_peaks_dbtp: report.channels.iter().map(|c| c.peak_dbfs).collect(),
            intervals: report.clipped_intervals.clone(),
            channel_intervals: report.channel_intervals.clone(),
            window_source_samples: report.window_samples.map(|n| n / 4),
        }
    }
}

/// Parses FFmpeg `astats=metadata=1:reset=1,ametadata=print:file=-` output lines into peak/RMS samples,
/// clipped peak intervals, and L/R channel balance.
pub fn parse_audio_peak_output(output: &str, clip_threshold_dbfs: f64) -> Option<AudioPeakReport> {
    let mut samples = Vec::new();
    let mut cur_time: Option<f64> = None;
    let mut cur_peak: Option<f64> = None;
    let mut cur_rms: Option<f64> = None;
    let mut ch1_rms_sum = 0.0f64;
    let mut ch1_rms_cnt = 0usize;
    let mut ch2_rms_sum = 0.0f64;
    let mut ch2_rms_cnt = 0usize;
    // Per channel: (max window peak, sum of window RMS energy, window count).
    let mut per_channel: std::collections::BTreeMap<usize, (f64, f64, usize)> = Default::default();
    let mut sample_rate: Option<u32> = None;
    let mut windows: Vec<PeakWindow> = Vec::new();
    // Integer pts per window, for exact window starts: older FFmpeg prints `pts_time` with
    // six significant digits, which past ~16 minutes is too coarse to tell adjacent windows.
    let mut window_pts: Vec<Option<i64>> = Vec::new();

    let flush = |time: &mut Option<f64>,
                 peak: &mut Option<f64>,
                 rms: &mut Option<f64>,
                 out: &mut Vec<AudioPeakSample>| {
        if let (Some(t), Some(p)) = (*time, *peak) {
            out.push(AudioPeakSample {
                time_secs: t,
                peak_dbfs: p,
                rms_dbfs: rms.unwrap_or(p),
            });
        }
        *peak = None;
        *rms = None;
    };

    for raw in output.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("lavfi.astats.")
            && let Some((chan, stat)) = rest.split_once('.')
            && let Ok(chan) = chan.parse::<usize>()
        {
            let entry = per_channel.entry(chan).or_insert((f64::NEG_INFINITY, 0.0, 0));
            if let Some(val) = stat.strip_prefix("Peak_level=").and_then(parse_db_value) {
                entry.0 = entry.0.max(val);
                if let Some(w) = windows.last_mut() {
                    w.2.push((chan, val));
                }
            } else if let Some(val) = stat.strip_prefix("RMS_level=").and_then(parse_db_value) {
                entry.1 += 10f64.powf(val / 10.0);
                entry.2 += 1;
            }
        }
        if let Some(rest) = line.split("pts_time:").nth(1) {
            flush(&mut cur_time, &mut cur_peak, &mut cur_rms, &mut samples);
            let tok = rest.split_whitespace().next().unwrap_or("");
            cur_time = tok.parse::<f64>().ok();
            let pts = line
                .split("pts:")
                .nth(1)
                .and_then(|r| r.split_whitespace().next())
                .and_then(|p| p.parse::<i64>().ok());
            if let Some(t) = cur_time {
                windows.push((t, None, Vec::new()));
                window_pts.push(pts);
            }
            // Audio frame timestamps count samples, so pts / pts_time is the sample rate.
            if sample_rate.is_none()
                && let Some(t) = cur_time.filter(|t| *t > 0.0)
                && let Some(pts) = pts
            {
                let rate = (pts as f64 / t).round();
                sample_rate = (1.0..=1_000_000.0).contains(&rate).then_some(rate as u32);
            }
        } else if let Some(val) = line.strip_prefix("lavfi.astats.Overall.Number_of_samples=") {
            if let Some(w) = windows.last_mut() {
                w.1 = val.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0);
            }
        } else if let Some(val) = line.strip_prefix("lavfi.astats.Overall.Peak_level=") {
            cur_peak = parse_db_value(val);
        } else if let Some(val) = line.strip_prefix("lavfi.astats.Overall.RMS_level=") {
            cur_rms = parse_db_value(val);
        } else if let Some(val) = line.strip_prefix("lavfi.astats.1.RMS_level=")
            && let Some(db) = parse_db_value(val)
            && db > -110.0
        {
            ch1_rms_sum += db;
            ch1_rms_cnt += 1;
        } else if let Some(val) = line.strip_prefix("lavfi.astats.2.RMS_level=")
            && let Some(db) = parse_db_value(val)
            && db > -110.0
        {
            ch2_rms_sum += db;
            ch2_rms_cnt += 1;
        }
    }
    flush(&mut cur_time, &mut cur_peak, &mut cur_rms, &mut samples);

    if samples.is_empty() {
        return None;
    }

    let max_peak_dbfs = samples
        .iter()
        .map(|s| s.peak_dbfs)
        .fold(f64::NEG_INFINITY, f64::max);
    let mean_rms_dbfs = samples.iter().map(|s| s.rms_dbfs).sum::<f64>() / samples.len() as f64;
    let clipped_windows = samples
        .iter()
        .filter(|s| s.peak_dbfs >= clip_threshold_dbfs)
        .count();

    let mut clipped_intervals: Vec<AudioPeakInterval> = Vec::new();
    let mut open_clip: Option<AudioPeakInterval> = None;
    for s in &samples {
        if s.peak_dbfs >= clip_threshold_dbfs {
            match &mut open_clip {
                Some(iv) => {
                    iv.end_secs = s.time_secs;
                    if s.peak_dbfs > iv.max_peak_dbfs {
                        iv.max_peak_dbfs = s.peak_dbfs;
                    }
                }
                None => {
                    open_clip = Some(AudioPeakInterval {
                        start_secs: s.time_secs,
                        end_secs: s.time_secs,
                        max_peak_dbfs: s.peak_dbfs,
                    });
                }
            }
        } else if let Some(iv) = open_clip.take() {
            clipped_intervals.push(iv);
        }
    }
    if let Some(iv) = open_clip.take() {
        clipped_intervals.push(iv);
    }

    let left_rms_dbfs = (ch1_rms_cnt > 0).then(|| ch1_rms_sum / ch1_rms_cnt as f64);
    let right_rms_dbfs = (ch2_rms_cnt > 0).then(|| ch2_rms_sum / ch2_rms_cnt as f64);
    let channel_balance_db = match (left_rms_dbfs, right_rms_dbfs) {
        (Some(l), Some(r)) => Some(r - l),
        _ => None,
    };
    let channels: Vec<AudioChannelLevel> = per_channel
        .into_iter()
        .map(|(channel, (peak, energy, count))| AudioChannelLevel {
            channel,
            peak_dbfs: if peak.is_finite() { peak } else { -120.0 },
            rms_dbfs: if count > 0 && energy > 0.0 {
                (10.0 * (energy / count as f64).log10()).max(-120.0)
            } else {
                -120.0
            },
        })
        .collect();
    if let Some(rate) = sample_rate.filter(|r| *r > 0) {
        for (window, pts) in windows.iter_mut().zip(&window_pts) {
            if let Some(pts) = pts {
                window.0 = *pts as f64 / f64::from(rate);
            }
        }
    }
    let source_samples = windows
        .iter()
        .map(|w| w.1)
        .sum::<Option<f64>>()
        .map(|n| n.round() as u64);
    let (channel_intervals, duration_secs) =
        channel_peak_intervals(&windows, sample_rate, clip_threshold_dbfs);
    let window_samples = windows.first().and_then(|w| w.1).map(|n| n.round() as usize);
    let imbalance_db = (channels.len() >= 2 && channels.iter().any(|c| c.rms_dbfs > -119.9)).then(|| {
        let max = channels.iter().map(|c| c.rms_dbfs).fold(f64::NEG_INFINITY, f64::max);
        let min = channels.iter().map(|c| c.rms_dbfs).fold(f64::INFINITY, f64::min);
        max - min
    });

    Some(AudioPeakReport {
        max_peak_dbfs,
        mean_rms_dbfs,
        clipped_windows,
        clip_threshold_dbfs,
        samples,
        clipped_intervals,
        left_rms_dbfs,
        right_rms_dbfs,
        channel_balance_db,
        channels,
        imbalance_db,
        sample_rate,
        true_peak: None,
        channel_intervals,
        duration_secs,
        window_samples,
        source_samples,
    })
}

/// One astats window: start time, samples per channel, and (channel, peak) readings.
type PeakWindow = (f64, Option<f64>, Vec<(usize, f64)>);

/// Merges per-channel windows at or above `threshold` into runs. A window ends at its start
/// plus its sample count over the rate, or at the next window's start when either is
/// unknown. Returns the runs (by start, then channel) and the end of the last window.
fn channel_peak_intervals(
    windows: &[PeakWindow],
    sample_rate: Option<u32>,
    threshold: f64,
) -> (Vec<AudioChannelPeakInterval>, Option<f64>) {
    let ends: Vec<f64> = windows
        .iter()
        .enumerate()
        .map(|(i, (start, samples, _))| match (samples, sample_rate) {
            (Some(n), Some(rate)) if rate > 0 => start + n / f64::from(rate),
            _ => windows.get(i + 1).map_or(*start, |next| next.0),
        })
        .collect();
    let mut done = Vec::new();
    let mut open: std::collections::BTreeMap<usize, AudioChannelPeakInterval> = Default::default();
    for ((start, _, peaks), &end) in windows.iter().zip(&ends) {
        for &(channel, peak) in peaks {
            if peak < threshold {
                done.extend(open.remove(&channel));
                continue;
            }
            match open.get_mut(&channel) {
                // Adjacent within 1 ms of container rounding: extend the run.
                Some(run) if (start - run.end_secs).abs() <= 0.001 => {
                    run.end_secs = end;
                    run.peak_dbfs = run.peak_dbfs.max(peak);
                }
                _ => {
                    let run = AudioChannelPeakInterval { channel, start_secs: *start, end_secs: end, peak_dbfs: peak };
                    done.extend(open.insert(channel, run));
                }
            }
        }
    }
    done.extend(open.into_values());
    done.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs).then(a.channel.cmp(&b.channel)));
    (done, ends.last().copied())
}

/// Stereo phase correlation interval where phase dropped below threshold (Swift `AudioPhaseAnalysisService.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPhaseInterval {
    pub start_secs: f64,
    pub end_secs: f64,
    pub min_phase: f64,
}

impl AudioPhaseInterval {
    pub fn duration_secs(&self) -> f64 {
        (self.end_secs - self.start_secs).max(0.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioPhaseReport {
    pub average_phase: f64,
    pub min_phase: f64,
    pub max_phase: f64,
    pub sample_count: usize,
    pub out_of_phase_intervals: Vec<AudioPhaseInterval>,
    pub out_of_phase_percent: f64,
    /// Downsampled `(time_secs, phase)` timeline points (`<= 240`, preserving local minima)
    /// for visual phase correlation charts.
    #[serde(default)]
    pub samples: Vec<(f64, f64)>,
    /// Mono fold-down level change in dB (measured `mono_lufs - stereo_lufs` when available,
    /// otherwise estimated analytically as `10 * log10((1 + average_phase) / 2)`).
    #[serde(default)]
    pub mono_folddown_db: Option<f64>,
    /// True when `mono_folddown_db` was measured directly via FFmpeg mono-sum instead of estimated.
    #[serde(default)]
    pub mono_folddown_measured: bool,
    /// Whole-source mid/side sample density, when the sample pass ran.
    #[serde(default)]
    pub scope: Option<AudioPhaseScope>,
    /// Per-window energy sums for the versioned JSON export. Not kept in saved reports.
    #[serde(default, skip_serializing)]
    pub windows: Option<AudioPhaseWindows>,
}

/// Whole-source phase scope (Swift `AudioPhaseScope`): a `dimension`² grid, row-major with
/// rows along mid = (L+R)/2 and columns along side = (L-R)/2, both on fixed ±1 full-scale
/// axes. Samples outside the grid are clamped to its edge and counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPhaseScope {
    pub dimension: usize,
    pub bins: Vec<u64>,
    pub clipped_samples: u64,
}

/// Energy sums over a block of stereo samples (Swift `AudioPhaseMeasurement`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PhaseEnergySums {
    pub sample_count: u64,
    /// ΣL²
    pub left: f64,
    /// ΣR²
    pub right: f64,
    /// Σ((L+R)/2)²
    pub mid: f64,
    /// Σ((L−R)/2)²
    pub side: f64,
    /// ΣLR
    pub cross: f64,
}

impl PhaseEnergySums {
    fn push(&mut self, l: f64, r: f64, m: f64, side: f64) {
        self.sample_count += 1;
        self.left += l * l;
        self.right += r * r;
        self.mid += m * m;
        self.side += side * side;
        self.cross += l * r;
    }

    fn add(&mut self, other: &Self) {
        self.sample_count += other.sample_count;
        self.left += other.left;
        self.right += other.right;
        self.mid += other.mid;
        self.side += other.side;
        self.cross += other.cross;
    }

    /// Uncentered normalized cross-product; `None` when either channel has zero energy.
    pub fn correlation(&self) -> Option<f64> {
        (self.left > 0.0 && self.right > 0.0)
            .then(|| (self.cross / self.left.sqrt() / self.right.sqrt()).clamp(-1.0, 1.0))
    }

    /// Mono energy relative to the mean channel energy, in dB. `None` is silence; negative
    /// infinity is exact cancellation of non-silent channels.
    pub fn mono_folddown_db(&self) -> Option<f64> {
        let reference = self.left / 2.0 + self.right / 2.0;
        (reference > 0.0).then(|| {
            if self.mid == 0.0 {
                f64::NEG_INFINITY
            } else {
                10.0 * (self.mid / reference).log10()
            }
        })
    }

    pub fn mid_rms(&self) -> f64 {
        (self.mid / self.sample_count.max(1) as f64).sqrt()
    }

    pub fn side_rms(&self) -> f64 {
        (self.side / self.sample_count.max(1) as f64).sqrt()
    }

    fn is_valid(&self) -> bool {
        let energies = [self.left, self.right, self.mid, self.side];
        let total = self.left + self.right;
        let tolerance = (total * 1e-9).max(1e-12);
        self.sample_count > 0
            && energies.iter().all(|e| e.is_finite() && *e >= 0.0)
            && self.cross.is_finite()
            && (2.0 * (self.mid + self.side) - total).abs() <= tolerance
            && ((self.mid - self.side) - self.cross).abs() <= tolerance
    }

    /// Swift's `AudioPhaseMeasurement` encoding.
    fn json(&self) -> Value {
        serde_json::json!({
            "sampleCount": self.sample_count,
            "leftEnergy": self.left,
            "rightEnergy": self.right,
            "midEnergy": self.mid,
            "sideEnergy": self.side,
            "crossProduct": self.cross,
            "correlation": finite_or_null(self.correlation()),
            "monoFoldDownDeltaDB": match self.mono_folddown_db() {
                None => Value::Null,
                Some(db) if db == f64::NEG_INFINITY => "-Infinity".into(),
                Some(db) => db.into(),
            },
            "midRMS": self.mid_rms(),
            "sideRMS": self.side_rms(),
        })
    }
}

/// Consecutive 4,800-frame energy windows of a phase analysis (Swift
/// `AudioPhaseAnalysisResult.windows`); the final window may be shorter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioPhaseWindows {
    pub sample_rate: u32,
    pub windows: Vec<PhaseEnergySums>,
    /// More windows than the 100,000 Swift keeps; the export refuses such reports.
    pub truncated: bool,
}

/// Accumulates stereo samples into the phase scope, the per-window energy sums and the
/// whole-source totals (Swift `AudioPhaseSampleCollector`).
#[derive(Debug, Clone)]
pub struct PhaseScopeAccumulator {
    bins: Vec<u64>,
    clipped: u64,
    totals: PhaseEnergySums,
    window: PhaseEnergySums,
    windows: Vec<PhaseEnergySums>,
    truncated: bool,
}

impl Default for PhaseScopeAccumulator {
    fn default() -> Self {
        Self::new()
    }
}

impl PhaseScopeAccumulator {
    pub const DIMENSION: usize = 33;
    /// Source sample frames per energy window (100 ms at 48 kHz).
    pub const WINDOW_FRAMES: u64 = 4_800;
    /// Windows kept before the report is marked truncated (about 2 h 46 min at 48 kHz).
    pub const MAX_WINDOWS: usize = 100_000;

    pub fn new() -> Self {
        Self {
            bins: vec![0; Self::DIMENSION * Self::DIMENSION],
            clipped: 0,
            totals: PhaseEnergySums::default(),
            window: PhaseEnergySums::default(),
            windows: Vec::new(),
            truncated: false,
        }
    }

    pub fn push(&mut self, l: f64, r: f64) {
        if !l.is_finite() || !r.is_finite() {
            return;
        }
        let m = l / 2.0 + r / 2.0;
        let side = l / 2.0 - r / 2.0;
        let half = (Self::DIMENSION - 1) as f64 / 2.0;
        let cell = |v: f64| ((v.clamp(-1.0, 1.0) + 1.0) * half).round() as usize;
        self.bins[cell(m) * Self::DIMENSION + cell(side)] += 1;
        if m.abs() > 1.0 || side.abs() > 1.0 {
            self.clipped += 1;
        }
        self.window.push(l, r, m, side);
        if self.window.sample_count == Self::WINDOW_FRAMES {
            self.flush_window();
        }
    }

    fn flush_window(&mut self) {
        if self.window.sample_count == 0 {
            return;
        }
        self.totals.add(&self.window);
        if self.windows.len() < Self::MAX_WINDOWS {
            self.windows.push(self.window);
        } else {
            self.truncated = true;
        }
        self.window = PhaseEnergySums::default();
    }

    /// Whole-source energy totals, including the unfinished window.
    pub fn totals(&self) -> PhaseEnergySums {
        let mut totals = self.totals;
        totals.add(&self.window);
        totals
    }

    /// The energy windows at `sample_rate`, closing the final partial window.
    pub fn finish_windows(&mut self, sample_rate: u32) -> AudioPhaseWindows {
        self.flush_window();
        AudioPhaseWindows {
            sample_rate,
            windows: self.windows.clone(),
            truncated: self.truncated,
        }
    }

    /// Consumes whole interleaved little-endian f32 stereo frames and returns the bytes used
    /// (a multiple of 8); keep the rest for the next chunk.
    pub fn push_f32le_stereo(&mut self, bytes: &[u8]) -> usize {
        let (frames, _) = bytes.as_chunks::<8>();
        for frame in frames {
            let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
            let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
            self.push(f64::from(l), f64::from(r));
        }
        frames.len() * 8
    }

    pub fn sample_count(&self) -> u64 {
        self.totals().sample_count
    }

    pub fn scope(&self) -> AudioPhaseScope {
        AudioPhaseScope { dimension: Self::DIMENSION, bins: self.bins.clone(), clipped_samples: self.clipped }
    }

    /// Mono fold-down energy relative to the mean channel energy, in dB (Swift
    /// `monoFoldDownDeltaDB`). `None` when both channels are silent; negative infinity when
    /// non-silent channels cancel exactly.
    pub fn mono_folddown_db(&self) -> Option<f64> {
        self.totals().mono_folddown_db()
    }
}

impl AudioPhaseReport {
    /// Returns the measured mono fold-down attenuation if present, otherwise computes the
    /// analytical estimate `10 * log10((1 + avg_phase) / 2)` from average correlation.
    pub fn effective_mono_folddown_db(&self) -> f64 {
        if let Some(db) = self.mono_folddown_db
            && db.is_finite()
        {
            return db;
        }
        let ratio = ((1.0 + self.average_phase) / 2.0).clamp(1e-6, 1.0);
        10.0 * ratio.log10()
    }
}

/// Parses `aphasemeter=video=0,ametadata=print:file=-` output lines into a phase correlation report.
pub fn parse_audio_phase_output(output: &str, warn_threshold: f64) -> Option<AudioPhaseReport> {
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut cur_time: Option<f64> = None;

    for raw in output.lines() {
        let line = raw.trim();
        if let Some(rest) = line.split("pts_time:").nth(1) {
            let tok = rest.split_whitespace().next().unwrap_or("");
            cur_time = tok.parse::<f64>().ok();
        } else if let Some(val) = line.strip_prefix("lavfi.aphasemeter.phase=")
            && let (Some(t), Ok(phase)) = (cur_time, val.trim().parse::<f64>())
            && phase.is_finite()
        {
            points.push((t, phase.clamp(-1.0, 1.0)));
        }
    }

    if points.is_empty() {
        return None;
    }

    let mut sum = 0.0;
    let mut min_p = f64::INFINITY;
    let mut max_p = f64::NEG_INFINITY;
    let mut bad_count = 0usize;
    let mut intervals: Vec<AudioPhaseInterval> = Vec::new();
    let mut open_interval: Option<AudioPhaseInterval> = None;

    for &(t, phase) in &points {
        sum += phase;
        if phase < min_p {
            min_p = phase;
        }
        if phase > max_p {
            max_p = phase;
        }
        if phase < warn_threshold {
            bad_count += 1;
            match &mut open_interval {
                Some(iv) => {
                    iv.end_secs = t;
                    if phase < iv.min_phase {
                        iv.min_phase = phase;
                    }
                }
                None => {
                    open_interval = Some(AudioPhaseInterval {
                        start_secs: t,
                        end_secs: t,
                        min_phase: phase,
                    });
                }
            }
        } else if let Some(iv) = open_interval.take() {
            intervals.push(iv);
        }
    }
    if let Some(iv) = open_interval.take() {
        intervals.push(iv);
    }

    let max_chart_points = 240usize;
    let samples = if points.len() <= max_chart_points {
        points.clone()
    } else {
        let bucket_size = points.len().div_ceil(max_chart_points);
        points
            .chunks(bucket_size)
            .map(|chunk| {
                // Preserve the worst (minimum) phase value in each bucket so out-of-phase dips stay visible.
                let mut worst = chunk[0];
                for &pt in &chunk[1..] {
                    if pt.1 < worst.1 {
                        worst = pt;
                    }
                }
                worst
            })
            .collect()
    };

    let average_phase = sum / points.len() as f64;
    let estimated_folddown = 10.0 * ((1.0 + average_phase) / 2.0).clamp(1e-6, 1.0).log10();

    Some(AudioPhaseReport {
        average_phase,
        min_phase: min_p,
        max_phase: max_p,
        sample_count: points.len(),
        out_of_phase_intervals: intervals,
        out_of_phase_percent: (bad_count as f64 / points.len() as f64) * 100.0,
        samples,
        mono_folddown_db: Some(estimated_folddown),
        mono_folddown_measured: false,
        scope: None,
        windows: None,
    })
}

/// Video event kinds detected by FFmpeg filters (Swift `VideoEventAnalysisService.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoEventKind {
    BlackFrame,
    FreezeFrame,
    SceneCut,
}

impl VideoEventKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::BlackFrame => "Black",
            Self::FreezeFrame => "Freeze",
            Self::SceneCut => "Scene Cut",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoEvent {
    pub kind: VideoEventKind,
    pub start_secs: f64,
    pub end_secs: Option<f64>,
    pub score: Option<f64>,
}

impl VideoEvent {
    pub fn duration_secs(&self) -> f64 {
        self.end_secs
            .map(|e| (e - self.start_secs).max(0.0))
            .unwrap_or(0.0)
    }
}

fn default_black_min_duration() -> f64 {
    0.5
}
fn default_picture_black_ratio() -> f64 {
    0.98
}
fn default_pixel_threshold() -> f64 {
    0.10
}
fn default_scene_threshold() -> f64 {
    10.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoEventReport {
    pub events: Vec<VideoEvent>,
    #[serde(default = "default_black_min_duration")]
    pub minimum_duration: f64,
    #[serde(default = "default_picture_black_ratio")]
    pub picture_black_ratio: f64,
    #[serde(default = "default_pixel_threshold")]
    pub pixel_threshold: f64,
    #[serde(default = "default_scene_threshold")]
    pub scene_threshold: f64,
    /// Source video frame rate, when the analyzer could read it.
    #[serde(default)]
    pub frame_rate: Option<f64>,
    /// Source start timecode; event timecodes and EDLs are offset by it (Swift
    /// `StitchMarkerMedia.timecode`).
    #[serde(default)]
    pub start_timecode: Option<String>,
    /// JPEG thumbnail per scene cut, in scene-cut order, when the analyzer made them
    /// (Swift `SceneCutAnalysisOutput.thumbnails`). In memory only; empty if the count
    /// didn't match the detected cuts.
    #[serde(skip)]
    pub scene_cut_thumbnails: Vec<Vec<u8>>,
}

impl Default for VideoEventReport {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            minimum_duration: default_black_min_duration(),
            picture_black_ratio: default_picture_black_ratio(),
            pixel_threshold: default_pixel_threshold(),
            scene_threshold: default_scene_threshold(),
            frame_rate: None,
            start_timecode: None,
            scene_cut_thumbnails: Vec::new(),
        }
    }
}

/// Source timecode at `secs` into a file whose first frame is `start_timecode`
/// (Swift `StitchMarkerExport.sourceTimecode`). `None` when the timecode or rate is unusable.
pub fn source_timecode_at(start_timecode: Option<&str>, secs: f64, fps: f64) -> Option<String> {
    let tc = start_timecode?.trim();
    if !fps.is_finite() || !(1.0..=240.0).contains(&fps) || !secs.is_finite() || secs < 0.0 {
        return None;
    }
    crate::metadata_edit::validate_timecode_with_fps(tc, Some(fps)).ok()?;
    crate::metadata_edit::offset_timecode_by_seconds(tc, secs, fps)
}

impl VideoEventReport {
    pub fn count_kind(&self, kind: VideoEventKind) -> usize {
        self.events.iter().filter(|e| e.kind == kind).count()
    }

    /// The analyzed source's frame rate, or `fallback` when it wasn't read.
    pub fn effective_fps(&self, fallback: f64) -> f64 {
        self.frame_rate
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(fallback)
    }

    /// Source timecode for `secs` (start timecode + offset), falling back to a timecode
    /// counted from `00:00:00:00` when the source has no start timecode.
    pub fn display_timecode(&self, secs: f64, fallback_fps: f64) -> String {
        let fps = self.effective_fps(fallback_fps);
        source_timecode_at(self.start_timecode.as_deref(), secs, fps)
            .unwrap_or_else(|| format_timecode(secs, fps))
    }

    /// Exports detected video events as a DaVinci Resolve / NLE CSV marker sheet.
    pub fn export_csv(&self, fps: f64) -> String {
        let rate = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            25.0
        };
        let mut out = String::from("Kind,Start_Seconds,End_Seconds,Duration_Seconds,Timecode,Score\n");
        for ev in &self.events {
            let end_str = ev
                .end_secs
                .map(|e| format!("{e:.3}"))
                .unwrap_or_default();
            let score_str = ev.score.map(|s| format!("{s:.2}")).unwrap_or_default();
            out.push_str(&format!(
                "{},{:.3},{},{:.3},{},{}\n",
                ev.kind.label(),
                ev.start_secs,
                end_str,
                ev.duration_secs(),
                self.display_timecode(ev.start_secs, rate),
                score_str,
            ));
        }
        out
    }

    /// Exports detected video events as a CMX 3600 DaVinci Resolve marker EDL.
    /// Events landing on the exact same video frame are coalesced because Resolve keeps only one
    /// marker per frame (ported from Swift `VideoEventExport.swift`).
    pub fn export_edl(&self, title: &str, fps: f64) -> String {
        let safe_title = crate::marker_export::sanitize_edl_label(title);
        self.export_edl_filtered(&safe_title, fps, None)
            .unwrap_or_else(|_| format!("TITLE: {safe_title}\r\nFCM: NON-DROP FRAME\r\n\r\n"))
    }

    /// Validated CMX 3600 DaVinci Resolve marker EDL export matching Swift's
    /// `docs/video-black-report-format.md` contract:
    /// - `Black N • <duration> s` / `Freeze N • <duration> s` / `Scene N • <score>` labels
    /// - Rejects frame rates > 60 fps, > 999 coalesced markers, or timestamps >= 24 hours
    /// - Uses `FCM: DROP FRAME` for 29.97/59.94 fps and CRLF line endings
    pub fn export_edl_filtered(
        &self,
        title: &str,
        fps: f64,
        kind_filter: Option<VideoEventKind>,
    ) -> Result<String, String> {
        let rate = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            25.0
        };
        if rate > 60.05 {
            return Err(format!(
                "CMX 3600 EDL supports frame rates up to 60 fps (source is {rate:.2} fps)."
            ));
        }

        struct CoalescedMarker {
            frame: i64,
            start_secs: f64,
            end_secs: f64,
            color: &'static str,
            labels: Vec<String>,
        }
        let mut coalesced: Vec<CoalescedMarker> = Vec::new();
        let mut black_n = 0usize;
        let mut freeze_n = 0usize;
        let mut scene_n = 0usize;

        for ev in &self.events {
            if let Some(k) = kind_filter
                && ev.kind != k
            {
                continue;
            }
            if ev.start_secs >= 86_400.0 || ev.end_secs.is_some_and(|e| e >= 86_400.0) {
                return Err(
                    "CMX 3600 EDL cannot represent events crossing the 24-hour timecode boundary."
                        .to_string(),
                );
            }
            let frame = (ev.start_secs * rate).round() as i64;
            let end_secs = ev.end_secs.unwrap_or(ev.start_secs + (1.0 / rate));
            let color = match ev.kind {
                VideoEventKind::BlackFrame => "ResolveColorRed",
                VideoEventKind::FreezeFrame => "ResolveColorYellow",
                VideoEventKind::SceneCut => "ResolveColorCyan",
            };
            let label = match ev.kind {
                VideoEventKind::BlackFrame => {
                    black_n += 1;
                    format!("Black {black_n} • {:.2} s", ev.duration_secs())
                }
                VideoEventKind::FreezeFrame => {
                    freeze_n += 1;
                    format!("Freeze {freeze_n} • {:.2} s", ev.duration_secs())
                }
                VideoEventKind::SceneCut => {
                    scene_n += 1;
                    if let Some(sc) = ev.score {
                        format!("Scene {scene_n} • {sc:.1}")
                    } else {
                        format!("Scene {scene_n}")
                    }
                }
            };
            if let Some(last) = coalesced.last_mut()
                && last.frame == frame
            {
                if !last.labels.contains(&label) {
                    last.labels.push(label);
                }
                last.end_secs = last.end_secs.max(end_secs);
            } else {
                coalesced.push(CoalescedMarker {
                    frame,
                    start_secs: ev.start_secs,
                    end_secs,
                    color,
                    labels: vec![label],
                });
            }
        }

        if coalesced.len() > 999 {
            return Err(format!(
                "CMX 3600 EDL supports at most 999 markers (found {}). Increase the minimum duration or threshold.",
                coalesced.len()
            ));
        }

        // Record times start at the source's start timecode (Swift `resolveEDL`), so markers
        // land on the clip in an NLE timeline that uses source timecode.
        let start_tc = self.start_timecode.as_deref().map(str::trim).filter(|tc| {
            crate::metadata_edit::validate_timecode_with_fps(tc, Some(rate)).is_ok()
        });
        let drop = match start_tc {
            Some(tc) => tc.contains(';') && crate::metadata_edit::is_drop_frame_rate(rate),
            None => crate::metadata_edit::is_drop_frame_rate(rate),
        };
        let start_frame = start_tc
            .and_then(|tc| crate::metadata_edit::parse_timecode_to_frames(tc, rate))
            .unwrap_or(0);
        let nominal = rate.round().max(1.0) as i64;
        let dropped_per_minute = if !drop {
            0
        } else if rate > 45.0 {
            4
        } else {
            2
        };
        let frames_per_day = nominal * 86_400 - dropped_per_minute * 1_296;
        let fcm = if drop { "DROP FRAME" } else { "NON-DROP FRAME" };
        let safe_title = crate::marker_export::sanitize_edl_label(title);
        let mut out = format!("TITLE: {safe_title}\r\nFCM: {fcm}\r\n\r\n");
        for (idx, m) in coalesced.iter().enumerate() {
            let duration_frames = (((m.end_secs - m.start_secs) * rate).round() as i64).max(1);
            let frame_in = start_frame + m.frame;
            let frame_out = frame_in + duration_frames;
            if frame_out >= frames_per_day {
                return Err(
                    "CMX 3600 EDL cannot represent events crossing the 24-hour timecode boundary."
                        .to_string(),
                );
            }
            let tc_in = crate::metadata_edit::format_frames_to_timecode(frame_in, rate, drop);
            let tc_out = crate::metadata_edit::format_frames_to_timecode(frame_out, rate, drop);
            out.push_str(&format!(
                "{:03}  001      V     C        {tc_in} {tc_out} {tc_in} {tc_out}\r\n",
                idx + 1
            ));
            out.push_str(&format!(
                " |C:{} |M:{} |D:{duration_frames}\r\n\r\n",
                m.color,
                m.labels.join(" / ")
            ));
        }
        Ok(out)
    }

    /// Exports black-frame detection intervals in Swift `VideoEventExport` schemaVersion 1 JSON
    /// (`docs/video-black-report-format.md`).
    pub fn export_black_semantic_json(&self, source_file_name: &str, timestamp_iso: &str) -> String {
        let intervals: Vec<serde_json::Value> = self
            .events
            .iter()
            .filter(|e| e.kind == VideoEventKind::BlackFrame)
            .map(|e| {
                let end = e.end_secs.unwrap_or(e.start_secs);
                serde_json::json!({
                    "start": e.start_secs,
                    "end": end,
                    "duration": e.duration_secs(),
                })
            })
            .collect();
        let payload = serde_json::json!({
            "schemaVersion": 1,
            "analysis": "source_video_black",
            "sourceFileName": source_file_name,
            "timestamp": timestamp_iso,
            "semantics": {
                "detector": "ffmpeg_blackdetect",
                "videoStream": "first_video_stream_excluding_attached_pictures_matching_0:V:0",
                "timeUnit": "seconds",
                "timeline": "file_relative",
                "intervalBoundaries": "first_black_frame_to_first_following_non_black_frame_or_last_frame_at_end_of_stream",
                "intervalDuration": "end_minus_start_seconds",
                "emptyIntervals": "complete_analysis_found_no_qualifying_black",
                "scope": "complete_source_video_independent_of_conversion_trims",
            },
            "result": {
                "minimumDuration": self.minimum_duration,
                "pictureBlackRatio": self.picture_black_ratio,
                "pixelThreshold": self.pixel_threshold,
                "intervals": intervals,
            }
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    /// Exports scene-cut timestamps in Swift `VideoEventExport` schemaVersion 1 JSON.
    pub fn export_scene_cut_semantic_json(
        &self,
        source_file_name: &str,
        timestamp_iso: &str,
    ) -> String {
        let cuts: Vec<serde_json::Value> = self
            .events
            .iter()
            .filter(|e| e.kind == VideoEventKind::SceneCut)
            .map(|e| {
                serde_json::json!({
                    "time": e.start_secs,
                    "score": e.score.unwrap_or(0.0),
                })
            })
            .collect();
        let payload = serde_json::json!({
            "schemaVersion": 1,
            "analysis": "source_video_scene_cuts",
            "sourceFileName": source_file_name,
            "timestamp": timestamp_iso,
            "semantics": {
                "detector": "ffmpeg_scdet",
                "videoStream": "first_video_stream_excluding_attached_pictures_matching_0:V:0",
                "timeUnit": "seconds",
                "timeline": "file_relative",
                "cutTime": "presentation_time_of_first_frame_after_cut",
                "score": "scdet_scene_change_score_0_to_100",
                "thresholdComparison": "greater_than_or_equal",
                "emptyCuts": "complete_analysis_found_no_qualifying_cuts",
                "scope": "complete_source_video_independent_of_conversion_trims",
            },
            "result": {
                "threshold": self.scene_threshold,
                "cuts": cuts,
            }
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Parses combined FFmpeg `blackdetect`, `freezedetect`, and `scdet` stderr output.
pub fn parse_video_events_stderr(stderr: &str) -> VideoEventReport {
    let mut events = Vec::new();
    let mut pending_freeze_start: Option<f64> = None;

    for raw in stderr.lines() {
        let line = raw.trim();
        if line.contains("black_start:") {
            if let Some(start) = extract_key_f64(line, "black_start:") {
                let end = extract_key_f64(line, "black_end:");
                events.push(VideoEvent {
                    kind: VideoEventKind::BlackFrame,
                    start_secs: start,
                    end_secs: end,
                    score: None,
                });
            }
        } else if line.contains("freeze_start:") {
            pending_freeze_start = extract_key_f64(line, "freeze_start:");
        } else if line.contains("freeze_end:") {
            if let Some(end) = extract_key_f64(line, "freeze_end:") {
                let start = pending_freeze_start.take().unwrap_or(end);
                events.push(VideoEvent {
                    kind: VideoEventKind::FreezeFrame,
                    start_secs: start,
                    end_secs: Some(end),
                    score: None,
                });
            }
        } else if line.contains("lavfi.scd.score:")
            && let Some(time) = extract_key_f64(line, "lavfi.scd.time:")
        {
            let score = extract_key_f64(line, "lavfi.scd.score:");
            events.push(VideoEvent {
                kind: VideoEventKind::SceneCut,
                start_secs: time,
                end_secs: None,
                score,
            });
        }
    }

    if let Some(start) = pending_freeze_start {
        events.push(VideoEvent {
            kind: VideoEventKind::FreezeFrame,
            start_secs: start,
            end_secs: None,
            score: None,
        });
    }

    events.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    VideoEventReport {
        events,
        ..VideoEventReport::default()
    }
}

/// Combined exportable analytics report (Swift `AnalyticsExporter.swift`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CombinedAnalyticsReport {
    pub file_name: String,
    pub loudness: Option<LoudnessMeasurement>,
    pub silence: Option<Vec<SilenceInterval>>,
    pub quality: Option<VideoQualityMetrics>,
    pub bitrate: Option<BitrateAnalysisReport>,
    pub audio_peak: Option<AudioPeakReport>,
    pub audio_phase: Option<AudioPhaseReport>,
    pub video_events: Option<VideoEventReport>,
}

impl CombinedAnalyticsReport {
    pub fn has_any(&self) -> bool {
        self.loudness.is_some()
            || self.silence.is_some()
            || self.quality.is_some()
            || self.bitrate.is_some()
            || self.audio_peak.is_some()
            || self.audio_phase.is_some()
            || self.video_events.is_some()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn to_markdown(&self) -> String {
        let mut md = format!("# Analytics Report — {}\n\n", self.file_name);
        if let Some(l) = &self.loudness {
            md.push_str("## Loudness (EBU R128)\n");
            md.push_str(&format!(
                "- Integrated: {:.2} LUFS\n- True Peak: {:.2} dBTP\n- LRA: {:.2} LU\n- Threshold: {:.2} LUFS\n\n",
                l.input_i, l.input_tp, l.input_lra, l.input_thresh
            ));
        }
        if let Some(b) = &self.bitrate {
            md.push_str("## Bitrate Profile\n");
            md.push_str(&format!(
                "- Average: {} | Peak: {} | Min: {}\n- Packets: {} | Keyframes: {}\n",
                format_bitrate(b.average_bps),
                format_bitrate(b.max_bps),
                format_bitrate(b.min_bps),
                b.total_packets,
                b.total_keyframes
            ));
            if let Some(gop) = b.average_gop_secs {
                md.push_str(&format!("- Avg GOP: {gop:.2}s\n"));
            }
            md.push('\n');
        }
        if let Some(p) = &self.audio_peak {
            md.push_str("## Audio Peak & RMS\n");
            md.push_str(&format!(
                "- Max Peak: {:.2} dBFS | Mean RMS: {:.2} dBFS | Clipped windows (>= {:.1} dBFS): {} ({} interval(s))\n",
                p.max_peak_dbfs,
                p.mean_rms_dbfs,
                p.clip_threshold_dbfs,
                p.clipped_windows,
                p.clipped_intervals.len()
            ));
            if let (Some(l), Some(r), Some(bal)) =
                (p.left_rms_dbfs, p.right_rms_dbfs, p.channel_balance_db)
            {
                md.push_str(&format!(
                    "- L/R Balance: {:+.2} dB (L {:.2} dBFS / R {:.2} dBFS)\n",
                    bal, l, r
                ));
            }
            md.push('\n');
        }
        if let Some(ph) = &self.audio_phase {
            md.push_str("## Audio Stereo Phase\n");
            let fold = ph.effective_mono_folddown_db();
            let fold_kind = if ph.mono_folddown_measured {
                "measured"
            } else {
                "estimated"
            };
            md.push_str(&format!(
                "- Avg Correlation: {:+.3} | Min: {:+.3} | Out-of-phase: {:.1}% ({} interval(s)) | Mono Fold-Down ({fold_kind}): {:+.2} dB\n\n",
                ph.average_phase,
                ph.min_phase,
                ph.out_of_phase_percent,
                ph.out_of_phase_intervals.len(),
                fold
            ));
        }
        if let Some(ev) = &self.video_events {
            md.push_str("## Video Events\n");
            md.push_str(&format!(
                "- Black intervals: {} | Freeze intervals: {} | Scene cuts: {}\n\n",
                ev.count_kind(VideoEventKind::BlackFrame),
                ev.count_kind(VideoEventKind::FreezeFrame),
                ev.count_kind(VideoEventKind::SceneCut)
            ));
        }
        if let Some(sil) = &self.silence {
            md.push_str(&format!("## Silence Detection ({} interval(s))\n", sil.len()));
            for iv in sil {
                md.push_str(&format!(
                    "- {} → {}\n",
                    format_duration(iv.start),
                    iv.end.map(format_duration).unwrap_or_else(|| "EOF".into())
                ));
            }
            md.push('\n');
        }
        if let Some(q) = &self.quality {
            md.push_str("## Video Quality Metrics\n");
            if let Some(psnr) = q.psnr_avg {
                md.push_str(&format!("- PSNR: {psnr:.2} dB\n"));
            }
            if let Some(xpsnr) = q.xpsnr {
                md.push_str(&format!("- XPSNR: {xpsnr:.2} dB\n"));
            }
            if let Some(ssim) = q.ssim_all {
                md.push_str(&format!("- SSIM: {ssim:.5}\n"));
            }
            if let Some(vmaf) = q.vmaf {
                md.push_str(&format!("- VMAF: {vmaf:.2}\n"));
            }
            if let Some(s2) = q.ssimulacra2 {
                md.push_str(&format!("- SSIMULACRA2: {s2:.2}"));
                if let (Some(min), Some(p5), Some(max)) =
                    (q.ssimulacra2_min, q.ssimulacra2_p5, q.ssimulacra2_max)
                {
                    md.push_str(&format!(" (min {min:.2}, p5 {p5:.2}, max {max:.2})"));
                }
                md.push('\n');
            }
            md.push_str(&format!("- Verdict: {}\n", q.quality_verdict()));
            if let Some(c) = &q.comparison {
                md.push_str(&format!("- Comparison: {}\n", c.summary()));
                for w in &c.warnings {
                    md.push_str(&format!("- Warning: {w}\n"));
                }
            }
            md.push('\n');
        }
        md
    }

    /// Generates a self-contained dark-studio HTML analytics report with inline SVG sparklines
    /// (cross-platform counterpart to Swift `AnalyticsExporter.swift` PDF/HTML export).
    pub fn to_html(&self) -> String {
        fn esc(s: &str) -> String {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        }

        fn svg_sparkline(values: &[f64], stroke: &str, fill: &str) -> String {
            let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
            if finite.len() < 2 {
                return String::new();
            }
            let min_v = finite.iter().copied().fold(f64::INFINITY, f64::min);
            let max_v = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = (max_v - min_v).max(1e-6);
            let w = 640.0;
            let h = 96.0;
            let mut pts = Vec::with_capacity(finite.len());
            for (i, &v) in finite.iter().enumerate() {
                let x = (i as f64 / (finite.len() - 1) as f64) * w;
                let y = h - 6.0 - ((v - min_v) / span) * (h - 12.0);
                pts.push(format!("{x:.1},{y:.1}"));
            }
            let poly = pts.join(" ");
            format!(
                "<svg viewBox=\"0 0 640 96\" class=\"chart\"><polygon points=\"0,96 {poly} 640,96\" fill=\"{fill}\" /><polyline points=\"{poly}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"2\" /></svg>"
            )
        }

        let mut sections = String::new();

        if let Some(q) = &self.quality {
            let mut cards = String::new();
            if let Some(v) = q.psnr_avg {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">PSNR</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.psnr_y {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">PSNR Y</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.psnr_u {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">PSNR U</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.psnr_v {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">PSNR V</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.psnr_min {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">PSNR Min</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.xpsnr {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">XPSNR</div><div class=\"v\">{v:.2} dB</div></div>"));
            }
            if let Some(v) = q.ssim_all {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">SSIM</div><div class=\"v\">{v:.5}</div></div>"));
            }
            if let Some(v) = q.vmaf {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">VMAF</div><div class=\"v\">{v:.2}</div></div>"));
            }
            if let Some(v) = q.ssimulacra2 {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">SSIMULACRA2</div><div class=\"v\">{v:.2}</div></div>"));
            }
            if let (Some(mn), Some(p5), Some(mx)) = (q.ssimulacra2_min, q.ssimulacra2_p5, q.ssimulacra2_max) {
                cards.push_str(&format!("<div class=\"card\"><div class=\"k\">SSIMULACRA2 Min/P5/Max</div><div class=\"v\">{mn:.1} / {p5:.1} / {mx:.1}</div></div>"));
            }
            cards.push_str(&format!("<div class=\"card\"><div class=\"k\">Verdict</div><div class=\"v\">{}</div></div>", esc(q.quality_verdict())));
            let q_vals: Vec<f64> = q
                .frame_samples
                .iter()
                .filter_map(|s| s.vmaf.or(s.ssim.map(|x| x * 100.0)).or(s.psnr))
                .collect();
            let q_chart = svg_sparkline(&q_vals, "#22c55e", "rgba(34,197,94,0.18)");
            let mut q_notes = String::new();
            if let Some(c) = &q.comparison {
                q_notes.push_str(&format!(
                    "<p style=\"color:#64748b;font-size:.85rem;\">{}</p>",
                    esc(&c.summary())
                ));
                for w in &c.warnings {
                    q_notes.push_str(&format!(
                        "<p style=\"color:#d97706;font-size:.85rem;\">⚠ {}</p>",
                        esc(w)
                    ));
                }
            }
            sections.push_str(&format!("<section><h2>Video Quality Metrics</h2><div class=\"grid\">{cards}</div>{q_notes}{q_chart}</section>"));
        }

        if let Some(l) = &self.loudness {
            sections.push_str(&format!(
                "<section><h2>Loudness (EBU R128)</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Integrated</div><div class=\"v\">{:.2} LUFS</div></div>\
                <div class=\"card\"><div class=\"k\">True Peak</div><div class=\"v\">{:.2} dBTP</div></div>\
                <div class=\"card\"><div class=\"k\">Loudness Range</div><div class=\"v\">{:.2} LU</div></div>\
                <div class=\"card\"><div class=\"k\">Threshold</div><div class=\"v\">{:.2} LUFS</div></div>\
                </div></section>",
                l.input_i, l.input_tp, l.input_lra, l.input_thresh
            ));
        }

        if let Some(sil) = &self.silence
            && !sil.is_empty()
        {
            let rows: String = sil
                .iter()
                .enumerate()
                .map(|(i, iv)| {
                    format!(
                        "<tr><td>{}</td><td>{:.2}s</td><td>{:.2}s</td><td>{:.2}s</td></tr>",
                        i + 1,
                        iv.start,
                        iv.end.unwrap_or(iv.start),
                        iv.duration.unwrap_or(0.0)
                    )
                })
                .collect();
            sections.push_str(&format!(
                "<section><h2>Silence Intervals ({})</h2><table><thead><tr><th>#</th><th>Start</th><th>End</th><th>Duration</th></tr></thead><tbody>{rows}</tbody></table></section>",
                sil.len()
            ));
        }

        if let Some(b) = &self.bitrate {
            let vals: Vec<f64> = b.buckets.iter().map(|bk| bk.bitrate_bps as f64).collect();
            let chart = svg_sparkline(&vals, "#38bdf8", "rgba(56,189,248,0.18)");
            sections.push_str(&format!(
                "<section><h2>Bitrate Profile</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Average</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Peak</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Min</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Keyframes</div><div class=\"v\">{}</div></div>\
                </div>{chart}</section>",
                esc(&format_bitrate(b.average_bps)),
                esc(&format_bitrate(b.max_bps)),
                esc(&format_bitrate(b.min_bps)),
                b.total_keyframes
            ));
        }

        if let Some(p) = &self.audio_peak {
            let vals: Vec<f64> = p.samples.iter().map(|s| s.peak_dbfs).collect();
            let chart = svg_sparkline(&vals, "#f59e0b", "rgba(245,158,11,0.18)");
            sections.push_str(&format!(
                "<section><h2>Audio Peak &amp; RMS</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Max Peak</div><div class=\"v\">{:.2} dBFS</div></div>\
                <div class=\"card\"><div class=\"k\">Mean RMS</div><div class=\"v\">{:.2} dBFS</div></div>\
                <div class=\"card\"><div class=\"k\">Clipped Windows</div><div class=\"v\">{}</div></div>\
                </div>{chart}</section>",
                p.max_peak_dbfs, p.mean_rms_dbfs, p.clipped_windows
            ));
        }

        if let Some(ph) = &self.audio_phase {
            let ph_vals: Vec<f64> = ph.samples.iter().map(|(_, v)| *v).collect();
            let ph_chart = svg_sparkline(&ph_vals, "#a78bfa", "rgba(167,139,250,0.18)");
            let iv_table = if ph.out_of_phase_intervals.is_empty() {
                String::new()
            } else {
                let rows: String = ph
                    .out_of_phase_intervals
                    .iter()
                    .enumerate()
                    .map(|(i, iv)| {
                        format!(
                            "<tr><td>{}</td><td>{:.2}s</td><td>{:.2}s</td><td>{:+.3}</td></tr>",
                            i + 1,
                            iv.start_secs,
                            iv.end_secs,
                            iv.min_phase
                        )
                    })
                    .collect();
                format!("<table><thead><tr><th>#</th><th>Start</th><th>End</th><th>Min Phase</th></tr></thead><tbody>{rows}</tbody></table>")
            };
            sections.push_str(&format!(
                "<section><h2>Stereo Phase Correlation</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Avg Correlation</div><div class=\"v\">{:+.3}</div></div>\
                <div class=\"card\"><div class=\"k\">Min Phase</div><div class=\"v\">{:+.3}</div></div>\
                <div class=\"card\"><div class=\"k\">Out-of-Phase</div><div class=\"v\">{:.1}% ({})</div></div>\
                </div>{ph_chart}{iv_table}</section>",
                ph.average_phase,
                ph.min_phase,
                ph.out_of_phase_percent,
                ph.out_of_phase_intervals.len()
            ));
        }

        if let Some(ev) = &self.video_events {
            let ev_table = if ev.events.is_empty() {
                String::new()
            } else {
                let rows: String = ev
                    .events
                    .iter()
                    .take(200)
                    .enumerate()
                    .map(|(i, e)| {
                        format!(
                            "<tr><td>{}</td><td>{}</td><td>{:.2}s</td><td>{:.2}s</td></tr>",
                            i + 1,
                            esc(e.kind.label()),
                            e.start_secs,
                            e.duration_secs()
                        )
                    })
                    .collect();
                format!("<table><thead><tr><th>#</th><th>Kind</th><th>Start</th><th>Duration</th></tr></thead><tbody>{rows}</tbody></table>")
            };
            sections.push_str(&format!(
                "<section><h2>Video Events</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Black Frames</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Freeze Intervals</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Scene Cuts</div><div class=\"v\">{}</div></div>\
                </div>{ev_table}</section>",
                ev.count_kind(VideoEventKind::BlackFrame),
                ev.count_kind(VideoEventKind::FreezeFrame),
                ev.count_kind(VideoEventKind::SceneCut)
            ));
        }

        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
            <title>Analytics Report — {title}</title>\
            <style>\
            @page{{size:A4;margin:14mm;}}\
            body{{background:#0b0f17;color:#e2e8f0;font-family:system-ui,-apple-system,sans-serif;max-width:920px;margin:2rem auto;padding:0 1.25rem;}}\
            section{{break-inside:avoid;margin-bottom:1.25rem;}}\
            h1{{font-size:1.5rem;margin-bottom:.25rem;}} h2{{font-size:1.05rem;color:#94a3b8;border-bottom:1px solid #1e293b;padding-bottom:.35rem;margin-top:1.5rem;}}\
            .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:.75rem;margin:.75rem 0;}}\
            .card{{background:#111827;border:1px solid #1f2937;border-radius:8px;padding:.75rem;break-inside:avoid;}}\
            .k{{font-size:.75rem;color:#94a3b8;text-transform:uppercase;letter-spacing:.04em;}}\
            .v{{font-size:1.15rem;font-weight:600;margin-top:.2rem;color:#f8fafc;}}\
            .chart{{width:100%;height:96px;background:#0f172a;border:1px solid #1e293b;border-radius:6px;margin-top:.5rem;}}\
            table{{width:100%;border-collapse:collapse;margin-top:.65rem;font-size:.82rem;}}\
            th,td{{text-align:left;padding:.35rem .5rem;border-bottom:1px solid #1e293b;}}\
            th{{color:#94a3b8;font-weight:600;}}\
            @media print{{\
              body{{background:#ffffff;color:#0f172a;margin:0;max-width:none;}}\
              h2{{color:#334155;border-bottom-color:#cbd5e1;}}\
              .card{{background:#f8fafc;border-color:#cbd5e1;}}\
              .k{{color:#475569;}} .v{{color:#0f172a;}}\
              .chart{{background:#f8fafc;border-color:#cbd5e1;}}\
              th,td{{border-bottom-color:#e2e8f0;color:#0f172a;}} th{{color:#334155;}}\
            }}\
            </style></head><body>\
            <h1>Analytics Report — {title}</h1>\
            <p style=\"color:#64748b;font-size:.85rem;\">Generated by Aagedal Media Converter 5.0</p>\
            {sections}</body></html>",
            title = esc(&self.file_name)
        )
    }
}

/// VMAF model variants built into the bundled libvmaf 3.2.1 (`-Dbuilt_in_models=true`)
/// (Swift `VMAFModel`). The serialized form is the libvmaf `version=` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VmafModel {
    #[default]
    #[serde(rename = "vmaf_v1.0.16_3d0h")]
    V1_0_16,
    #[serde(rename = "vmaf_v1.0.16_5d0h")]
    V1_0_16Phone,
    #[serde(rename = "vmaf_v1.0.16_1d5h_2160")]
    V1_0_16Uhd,
    #[serde(rename = "vmaf_v1.0.16_hfr_3d0h")]
    V1_0_16Hfr,
    #[serde(rename = "vmaf_v1.0.16_hfr_5d0h")]
    V1_0_16PhoneHfr,
    #[serde(rename = "vmaf_v1.0.16_hfr_1d5h_2160")]
    V1_0_16UhdHfr,
    #[serde(rename = "vmaf_v0.6.1")]
    V0_6_1,
    #[serde(rename = "vmaf_v0.6.1neg")]
    V0_6_1Neg,
    #[serde(rename = "vmaf_4k_v0.6.1")]
    Uhd4kV0_6_1,
}

impl VmafModel {
    /// Picker order (matches Swift `VMAFModel.allCases`).
    pub const ALL: [Self; 9] = [
        Self::V1_0_16,
        Self::V1_0_16Phone,
        Self::V1_0_16Uhd,
        Self::V1_0_16Hfr,
        Self::V1_0_16PhoneHfr,
        Self::V1_0_16UhdHfr,
        Self::V0_6_1,
        Self::V0_6_1Neg,
        Self::Uhd4kV0_6_1,
    ];

    /// libvmaf built-in model `version=` string; also the persisted settings key.
    pub fn version(self) -> &'static str {
        match self {
            Self::V1_0_16 => "vmaf_v1.0.16_3d0h",
            Self::V1_0_16Phone => "vmaf_v1.0.16_5d0h",
            Self::V1_0_16Uhd => "vmaf_v1.0.16_1d5h_2160",
            Self::V1_0_16Hfr => "vmaf_v1.0.16_hfr_3d0h",
            Self::V1_0_16PhoneHfr => "vmaf_v1.0.16_hfr_5d0h",
            Self::V1_0_16UhdHfr => "vmaf_v1.0.16_hfr_1d5h_2160",
            Self::V0_6_1 => "vmaf_v0.6.1",
            Self::V0_6_1Neg => "vmaf_v0.6.1neg",
            Self::Uhd4kV0_6_1 => "vmaf_4k_v0.6.1",
        }
    }

    /// Parses a persisted settings key. Accepts libvmaf version strings and the legacy
    /// Rust keys (`default`, `4k`, `phone`); anything unknown falls back to the default model.
    pub fn from_key(key: &str) -> Self {
        let key = key.trim();
        if let Some(model) = Self::ALL.iter().copied().find(|m| m.version().eq_ignore_ascii_case(key)) {
            return model;
        }
        match key.to_ascii_lowercase().as_str() {
            "4k" | "uhd" | "2160p" => Self::V1_0_16Uhd,
            "phone" | "mobile" => Self::V1_0_16Phone,
            "neg" => Self::V0_6_1Neg,
            _ => Self::default(),
        }
    }

    /// v1 models add CAMBI banding and chroma features; Swift promotes both inputs to
    /// 10-bit before scaling and passes the encoded bit depth to CAMBI.
    pub fn uses_v1_features(self) -> bool {
        !matches!(self, Self::V0_6_1 | Self::V0_6_1Neg | Self::Uhd4kV0_6_1)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::V1_0_16 => "VMAF v1.0.16 (Default)",
            Self::V1_0_16Phone => "VMAF v1.0.16 (Phone)",
            Self::V1_0_16Uhd => "VMAF v1.0.16 (4K)",
            Self::V1_0_16Hfr => "VMAF v1.0.16 (50/60 fps)",
            Self::V1_0_16PhoneHfr => "VMAF v1.0.16 (Phone, 50/60 fps)",
            Self::V1_0_16UhdHfr => "VMAF v1.0.16 (4K, 50/60 fps)",
            Self::V0_6_1 => "VMAF v0.6.1 (Legacy)",
            Self::V0_6_1Neg => "VMAF v0.6.1neg (No Enhancement Gain)",
            Self::Uhd4kV0_6_1 => "VMAF 4K v0.6.1 (4K content)",
        }
    }

    /// Compact picker label.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::V1_0_16 => "v1 Default",
            Self::V1_0_16Phone => "v1 Phone",
            Self::V1_0_16Uhd => "v1 4K",
            Self::V1_0_16Hfr => "v1 50/60",
            Self::V1_0_16PhoneHfr => "v1 Phone 50/60",
            Self::V1_0_16UhdHfr => "v1 4K 50/60",
            Self::V0_6_1 => "v0.6.1",
            Self::V0_6_1Neg => "v0.6.1 NEG",
            Self::Uhd4kV0_6_1 => "4K v0.6.1",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::V1_0_16 | Self::V1_0_16Hfr => {
                "VMAF v1 for 1080p viewing at three screen heights. Includes banding and chroma assessment. Choose the 50/60 fps variant for high-frame-rate video."
            }
            Self::V1_0_16Phone | Self::V1_0_16PhoneHfr => {
                "VMAF v1 for phone viewing at five screen heights. Choose the 50/60 fps variant for high-frame-rate video."
            }
            Self::V1_0_16Uhd | Self::V1_0_16UhdHfr => {
                "VMAF v1 for 4K viewing at 1.5 screen heights, with scores from 0 to 100. Choose the 50/60 fps variant for high-frame-rate video."
            }
            Self::V0_6_1 => "Previous-generation VMAF model. Retained for comparison with earlier scores.",
            Self::V0_6_1Neg => "Penalizes enhancement artifacts. Use when encoder may sharpen or upscale.",
            Self::Uhd4kV0_6_1 => "Optimized for 4K/UHD content. Use for high-resolution videos.",
        }
    }

    /// Models to try, in order, when `self` is missing from the FFmpeg build's libvmaf
    /// (older libvmaf releases ship only the v0.6.x models).
    pub fn fallback_chain(self) -> Vec<Self> {
        let mut chain = vec![self];
        if matches!(self, Self::V1_0_16Uhd | Self::V1_0_16UhdHfr) {
            chain.push(Self::Uhd4kV0_6_1);
        }
        if self != Self::V0_6_1 {
            chain.push(Self::V0_6_1);
        }
        chain
    }
}

/// Normalizes a persisted VMAF model key to its libvmaf version string, migrating the legacy
/// `default` / `4k` / `phone` keys.
pub fn canonical_vmaf_model_key(key: &str) -> String {
    VmafModel::from_key(key).version().to_string()
}

/// Serde `deserialize_with` helper migrating legacy VMAF model keys on load.
pub fn deserialize_vmaf_model_key<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(canonical_vmaf_model_key(&raw))
}

/// The source interval an output was encoded from (Swift `AnalyticsSourceRange`). Quality
/// comparisons seek the source to `start` and stop at `end`, so trimmed encodes are scored
/// against the matching source frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct QualitySourceRange {
    pub start: f64,
    #[serde(default)]
    pub end: Option<f64>,
}

impl QualitySourceRange {
    /// Builds a range from a queue item's trim points; `None` when the encode is untrimmed.
    pub fn from_trim(start: Option<f64>, end: Option<f64>) -> Option<Self> {
        let start = start.filter(|s| s.is_finite() && *s > 0.0005).unwrap_or(0.0);
        let end = end.filter(|e| e.is_finite() && *e > start + 0.0005);
        (start > 0.0 || end.is_some()).then_some(Self { start, end })
    }

    pub fn duration(&self) -> Option<f64> {
        self.end.map(|e| e - self.start)
    }

    pub fn is_full(&self) -> bool {
        self.start <= 0.0 && self.end.is_none()
    }

    pub fn is_valid(&self) -> bool {
        self.start.is_finite()
            && self.start >= 0.0
            && self.end.is_none_or(|e| e.is_finite() && e > self.start)
    }

    /// FFmpeg input options placed before the source `-i`.
    pub fn input_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.start > 0.0 {
            args.push("-ss".to_string());
            args.push(format!("{:.6}", self.start));
        }
        if let Some(d) = self.duration() {
            args.push("-t".to_string());
            args.push(format!("{d:.6}"));
        }
        args
    }
}

/// Timing metadata for one side of a quality comparison (Swift `AnalyticsTiming`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct QualityTiming {
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub frame_rate: Option<f64>,
    #[serde(default)]
    pub frame_count: Option<u64>,
}

/// How a quality comparison was set up (Swift `AnalyticsComparison`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QualityComparison {
    /// `true`: encoded scaled to source resolution; `false`: source scaled to encoded resolution.
    pub compare_at_source_res: bool,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    pub source_range: QualitySourceRange,
    /// libvmaf model actually used (after any fallback).
    #[serde(default)]
    pub vmaf_model: Option<VmafModel>,
    #[serde(default)]
    pub source_timing: Option<QualityTiming>,
    #[serde(default)]
    pub encoded_timing: Option<QualityTiming>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl QualityComparison {
    /// One-line description in the style of Swift `AnalyticsComparison.summary`.
    pub fn summary(&self) -> String {
        let mut text = if self.compare_at_source_res {
            "Source resolution".to_string()
        } else {
            "Encoded resolution".to_string()
        };
        if let (Some(w), Some(h)) = (self.width, self.height) {
            text.push_str(&format!(" ({w} × {h})"));
        }
        text.push_str(" • bicubic • source start ");
        text.push_str(&format_seconds_compact(self.source_range.start));
        if let Some(end) = self.source_range.end {
            text.push_str(", end ");
            text.push_str(&format_seconds_compact(end));
        }
        if let Some(model) = self.vmaf_model {
            text.push_str(" • ");
            text.push_str(model.version());
            if model.uses_v1_features() {
                text.push_str(" (YUV 4:2:0 10-bit before scaling)");
            }
        }
        text
    }
}

fn format_seconds_compact(secs: f64) -> String {
    let s = format!("{secs:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}s")
}

/// Port of Swift `AnalyticsComparison.timingWarnings`: flags duration, frame-rate and
/// frame-count mismatches between the source interval and the encoded file.
pub fn quality_timing_warnings(
    source: Option<&QualityTiming>,
    encoded: Option<&QualityTiming>,
    range: &QualitySourceRange,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let source_duration = source
        .and_then(|s| s.duration)
        .map(|d| (d - range.start).max(0.0));
    let expected = range.duration().or(source_duration);
    let rate = encoded
        .and_then(|e| e.frame_rate)
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(24.0);
    let tolerance = (1.0 / rate).max(0.05);
    if let (Some(expected), Some(actual)) = (expected, encoded.and_then(|e| e.duration))
        && (expected - actual).abs() > tolerance
    {
        warnings.push(
            "Source interval and encoded duration differ; only overlapping video is compared."
                .to_string(),
        );
    }
    if let (Some(a), Some(b)) = (
        source.and_then(|s| s.frame_rate),
        encoded.and_then(|e| e.frame_rate),
    ) && (a - b).abs() > 0.01
    {
        warnings.push(
            "Frame rates differ; timestamp matching may repeat or drop frames.".to_string(),
        );
    }
    if range.is_full()
        && let (Some(a), Some(b)) = (
            source.and_then(|s| s.frame_count),
            encoded.and_then(|e| e.frame_count),
        )
        && a != b
    {
        warnings.push(format!(
            "Source and encoded frame counts differ ({a} versus {b})."
        ));
    }
    let incomplete = source.and_then(|s| s.duration).is_none()
        || encoded.and_then(|e| e.duration).is_none()
        || source.and_then(|s| s.frame_rate).is_none()
        || encoded.and_then(|e| e.frame_rate).is_none();
    if incomplete {
        warnings.push(
            "Timing metadata is incomplete; frame alignment could not be fully checked."
                .to_string(),
        );
    }
    warnings
}

fn parse_db_value(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("-inf") || s.eq_ignore_ascii_case("inf") {
        return Some(-120.0);
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn extract_key_f64(line: &str, key: &str) -> Option<f64> {
    let idx = line.find(key)?;
    let rest = line[idx + key.len()..].trim_start();
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        .collect();
    token.parse::<f64>().ok().filter(|v| v.is_finite())
}

// ── Per-analysis JSON reports (Swift `AnalyticsExporter` versioned schemas) ─────────────

/// Audio program an analysis measured (Swift `LoudnessPresentation`). Indices are
/// audio-relative (`0:a:N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnalysisPresentation {
    /// One whole audio stream.
    Track(usize),
    /// Two mono streams as left and right.
    Stereo([usize; 2]),
    /// Six mono streams as L, R, C, LFE, Ls, Rs.
    Surround51([usize; 6]),
}

impl AnalysisPresentation {
    pub fn indices(&self) -> Vec<usize> {
        match self {
            Self::Track(i) => vec![*i],
            Self::Stereo(pair) => pair.to_vec(),
            Self::Surround51(six) => six.to_vec(),
        }
    }

    pub fn is_grouped(&self) -> bool {
        !matches!(self, Self::Track(_))
    }

    /// `{type, audioRelativeTrackIndices, channelOrder}`, plus `channelLayout` for the peak and
    /// silence reports.
    fn context_json(&self, with_layout: bool) -> Value {
        let (kind, layout, order): (&str, &str, &[&str]) = match self {
            Self::Track(_) => ("track", "source_track_layout", &["all_source_track_channels_in_decoded_order"]),
            Self::Stereo(_) => ("stereo", "stereo", &["FL", "FR"]),
            Self::Surround51(_) => ("surround51", "5.1(side)", &["FL", "FR", "FC", "LFE", "SL", "SR"]),
        };
        let mut v = serde_json::json!({
            "type": kind,
            "audioRelativeTrackIndices": self.indices(),
            "channelOrder": order,
        });
        if with_layout {
            v["channelLayout"] = layout.into();
        }
        v
    }

    /// Swift's synthesized enum coding, used inside `result` of the silence report.
    fn swift_enum_json(&self) -> Value {
        match self {
            Self::Track(i) => serde_json::json!({ "track": { "_0": i } }),
            Self::Stereo([l, r]) => serde_json::json!({ "stereo": { "left": l, "right": r } }),
            Self::Surround51(six) => serde_json::json!({ "surround51": { "_0": six } }),
        }
    }

    fn is_valid(&self) -> bool {
        let indices = self.indices();
        let mut unique = indices.clone();
        unique.sort_unstable();
        unique.dedup();
        unique.len() == indices.len()
    }
}

/// `2027-01-01T12:00:00Z`, as Swift's `.iso8601` date encoding.
pub fn format_utc_iso8601(secs: u64) -> String {
    let base = crate::history::format_utc_timestamp(secs);
    let (date, hours_mins) = base.split_once(' ').unwrap_or((base.as_str(), "00:00"));
    format!("{date}T{hours_mins}:{:02}Z", secs % 60)
}

/// Rebuilds objects with sorted keys (Swift exports use `.sortedKeys`).
fn sorted_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted_json(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted_json).collect()),
        other => other,
    }
}

fn finish_report(report: Value) -> Result<String, String> {
    serde_json::to_string_pretty(&sorted_json(report)).map_err(|e| e.to_string())
}

fn finite_or_null(value: Option<f64>) -> Value {
    value.filter(|v| v.is_finite()).map_or(Value::Null, Value::from)
}

/// Peak levels: the parser's -120 dB floor is digital silence, written as `"-Infinity"`.
fn level_json(db: f64) -> Value {
    if db <= -120.0 || db == f64::NEG_INFINITY {
        "-Infinity".into()
    } else if db.is_finite() {
        db.into()
    } else {
        "Infinity".into()
    }
}

/// Whole-program loudness report, schema version 1 (Swift `loudnessJSON`). One entry per
/// measured program, with every 100 ms reading.
pub fn loudness_report_json(
    results: &[(AnalysisPresentation, &LoudnessMeasurement)],
    source_file_name: &str,
    timestamp_secs: u64,
) -> Result<String, String> {
    let invalid = || "Invalid loudness report.".to_string();
    let mut seen = Vec::new();
    for (presentation, _) in results {
        if !presentation.is_valid() || seen.contains(presentation) {
            return Err(invalid());
        }
        seen.push(*presentation);
    }
    if results.is_empty() {
        return Err(invalid());
    }
    let mut measurements = Vec::with_capacity(results.len());
    for (presentation, m) in results {
        let mut previous: Option<f64> = None;
        let mut samples = Vec::with_capacity(m.readings.len());
        for r in &m.readings {
            if !r.seconds.is_finite() || r.seconds < 0.0 || previous.is_some_and(|p| r.seconds <= p) {
                return Err(invalid());
            }
            previous = Some(r.seconds);
            samples.push(serde_json::json!({
                "seconds": r.seconds,
                "momentaryLUFS": finite_or_null(r.momentary_lufs),
                "shortTermLUFS": finite_or_null(r.short_term_lufs),
                "peakDBFS": finite_or_null(r.peak_dbfs),
                "rmsDBFS": finite_or_null(r.rms_dbfs),
            }));
        }
        // loudnorm reports -inf for programs entirely below the gate.
        let integrated = if m.input_i.is_finite() { m.input_i } else { -70.0 };
        let range = if m.input_lra.is_finite() { m.input_lra.max(0.0) } else { 0.0 };
        measurements.push(serde_json::json!({
            "presentation": presentation.context_json(false),
            "integratedLUFS": integrated,
            "loudnessRangeLU": range,
            "maximumTruePeakDBTP": finite_or_null(Some(m.input_tp)),
            "samples": samples,
        }));
    }
    finish_report(serde_json::json!({
        "schemaVersion": 1,
        "analysis": "whole_program_loudness",
        "sourceFileName": source_file_name,
        "timestamp": format_utc_iso8601(timestamp_secs),
        "semantics": {
            "scope": "complete_selected_file_independent_of_volume_mute_and_conversion_trims",
            "trackIndexing": "zero_based_audio_relative_matching_0:a:index",
            "timeline": "seconds_relative_to_selected_audio_presentation_start",
            "integrated": "gated_whole_program_LUFS_not_average_of_timeline_readings",
            "belowGate": "integrated_LUFS_at_or_below_minus70_means_below_gate",
            "loudnessRange": "LU_not_considered_stable_for_programs_shorter_than_one_minute",
            "maximumTruePeak": "dBTP_across_all_selected_channels_null_when_unavailable",
            "truePeakMethod": "FFmpeg_loudnorm_measured_input_true_peak_no_certification",
            "windowing": "100_ms_readings_momentary_400_ms_short_term_3_s",
            "levels": "unweighted_sample_peak_and_RMS_dBFS_across_selected_channels_per_window",
            "unavailableReading": "null_means_below_gate_silence_or_incomplete_window_not_zero",
            "samples": "full_resolution_measurements_without_chart_decimation",
        },
        "results": measurements,
    }))
}

/// Silence report, schema version 1 (Swift `silenceJSON`). Intervals without a reported end
/// are left out.
pub fn silence_report_json(
    presentation: AnalysisPresentation,
    threshold_dbfs: f64,
    minimum_duration_secs: f64,
    intervals: &[SilenceInterval],
    source_file_name: &str,
    timestamp_secs: u64,
) -> Result<String, String> {
    let invalid = || "Invalid silence report.".to_string();
    if !presentation.is_valid()
        || !threshold_dbfs.is_finite()
        || !(-120.0..=0.0).contains(&threshold_dbfs)
        || !minimum_duration_secs.is_finite()
        || minimum_duration_secs <= 0.0
    {
        return Err(invalid());
    }
    let mut previous_end = 0.0f64;
    let mut out = Vec::with_capacity(intervals.len());
    for iv in intervals {
        let Some(end) = iv.end else { continue };
        let start = iv.start.max(0.0);
        if !start.is_finite() || !end.is_finite() || end <= start || start < previous_end {
            return Err(invalid());
        }
        previous_end = end;
        out.push(serde_json::json!({ "start": start, "end": end, "duration": end - start }));
    }
    finish_report(serde_json::json!({
        "schemaVersion": 1,
        "analysis": "source_sample_silence",
        "sourceFileName": source_file_name,
        "timestamp": format_utc_iso8601(timestamp_secs),
        "presentation": presentation.context_json(true),
        "semantics": {
            "trackIndexing": "zero_based_audio_relative_matching_0:a:index",
            "timeUnit": "seconds",
            "timeline": "file_relative_including_initial_audio_offset",
            "thresholdUnit": "dBFS",
            "measurement": "absolute_decoded_source_sample_amplitude_not_rms_loudness_or_true_peak",
            "thresholdComparison": "strictly_less_than",
            "channelAggregation": "all_selected_channels_below_threshold_together",
            "minimumDuration": "continuous_silence_required_before_reporting_interval",
            "intervalBoundaries": "detected_silence_start_and_end_including_filter_reported_end_of_audio",
            "intervalDuration": "end_minus_start_seconds",
            "absentAudio": "initial_audio_offset_is_not_synthesized_silence",
            "emptyIntervals": "complete_analysis_found_no_qualifying_silence",
            "scope": "complete_selected_source_presentation_independent_of_volume_mute_and_conversion_trims",
        },
        "result": {
            "presentation": presentation.swift_enum_json(),
            "settings": { "thresholdDBFS": threshold_dbfs, "minimumDuration": minimum_duration_secs },
            "intervals": out,
        },
    }))
}

/// Source stereo phase report, schema version 1 (Swift `audioPhaseJSON`): every 4,800-frame
/// window's energy sums, the totals and the 33 × 33 mid/side density.
pub fn audio_phase_report_json(
    report: &AudioPhaseReport,
    presentation: AnalysisPresentation,
    source_file_name: &str,
    timestamp_secs: u64,
) -> Result<String, String> {
    let invalid = || "Invalid stereo phase report.".to_string();
    let kind = match presentation {
        AnalysisPresentation::Track(_) => "track",
        AnalysisPresentation::Stereo(_) => "stereo",
        AnalysisPresentation::Surround51(_) => return Err(invalid()),
    };
    let (Some(data), Some(scope)) = (report.windows.as_ref(), report.scope.as_ref()) else {
        return Err("Run the phase analysis again to export it.".to_string());
    };
    if data.truncated {
        return Err("Phase analysis exceeded the 100,000-window limit.".to_string());
    }
    let window = PhaseScopeAccumulator::WINDOW_FRAMES;
    let last = data.windows.len().saturating_sub(1);
    if !presentation.is_valid()
        || data.sample_rate == 0
        || data.windows.is_empty()
        || data
            .windows
            .iter()
            .enumerate()
            .any(|(i, w)| !w.is_valid() || w.sample_count > window || (i < last && w.sample_count != window))
    {
        return Err(invalid());
    }
    let mut totals = PhaseEnergySums::default();
    let rate = f64::from(data.sample_rate);
    let mut elapsed = 0u64;
    let windows: Vec<Value> = data
        .windows
        .iter()
        .map(|w| {
            totals.add(w);
            let start = elapsed as f64 / rate;
            elapsed += w.sample_count;
            serde_json::json!({ "start": start, "end": elapsed as f64 / rate, "measurement": w.json() })
        })
        .collect();
    let binned: u64 = scope.bins.iter().sum();
    if scope.dimension != PhaseScopeAccumulator::DIMENSION
        || scope.bins.len() != scope.dimension * scope.dimension
        || binned != totals.sample_count
        || scope.clipped_samples > totals.sample_count
    {
        return Err(invalid());
    }
    let duration = elapsed as f64 / rate;
    finish_report(serde_json::json!({
        "schemaVersion": 1,
        "analysis": "source_stereo_phase_analysis",
        "sourceFileName": source_file_name,
        "timestamp": format_utc_iso8601(timestamp_secs),
        "presentation": {
            "type": kind,
            "audioRelativeTrackIndices": presentation.indices(),
            "channelOrder": ["L", "R"],
        },
        "semantics": {
            "scope": "complete_source_presentation_independent_of_volume_mute_and_conversion_trims",
            "timeUnit": "seconds",
            "timeline": "file_relative_including_initial_audio_offset",
            "duration": "end_of_decoded_audio_on_file_timeline",
            "trackIndexing": "zero_based_audio_relative_matching_0:a:index",
            "correlation": "uncentered_sum_LR_divided_by_sqrt_sum_L2_sum_R2_no_DC_removal",
            "unavailableCorrelation": "null_when_either_channel_has_zero_energy",
            "monoFoldDown": "M=(L+R)/2",
            "monoFoldDownDeltaDB": "10_log10_sum_M2_divided_by_mean_sum_L2_sum_R2",
            "unavailableMonoFoldDown": "null_when_both_channels_are_silent",
            "negativeInfinity": "-Infinity_means_exact_mono_cancellation_of_non_silent_channels",
            "midSide": "mid=(L+R)/2_side=(L-R)/2",
            "rmsUnit": "linear_full_scale",
            "weighting": "unweighted_source_samples_not_LUFS_or_frequency_dependent_phase",
            "windowing": "4800_native_sample_frames_unpadded_final_window",
            "sourceTimestampTolerance": "1_ms_container_rounding_before_reframing",
            "totals": "sample_energy_sums_not_average_window_correlations",
            "phaseDisplay": "33_by_33_row_major_y_mid_x_side_nearest_bins_fixed_minus1_plus1_clamped_no_gain_normalization",
        },
        "result": {
            "presentation": presentation.swift_enum_json(),
            "sampleRate": data.sample_rate,
            "windowSourceSamples": window,
            "windows": windows,
            "totals": totals.json(),
            "scope": {
                "dimension": scope.dimension,
                "bins": scope.bins,
                "clippedSampleCount": scope.clipped_samples,
            },
            "duration": duration,
        },
    }))
}

/// Sample peak and channel balance report (Swift `audioPeakJSON`): schema version 1 for one
/// track, 2 for a mono pair or 5.1 group, 3 when estimated true peaks were measured.
pub fn audio_peak_report_json(
    report: &AudioPeakReport,
    presentation: AnalysisPresentation,
    imbalance_threshold_db: f64,
    source_file_name: &str,
    timestamp_secs: u64,
) -> Result<String, String> {
    let invalid = || "Invalid audio peak report or presentation.".to_string();
    let grouped = presentation.is_grouped();
    let channel_ids: Vec<usize> = report.channels.iter().map(|c| c.channel).collect();
    let expected: Vec<usize> = (1..=report.channels.len()).collect();
    let valid_count = match presentation {
        AnalysisPresentation::Track(_) => !report.channels.is_empty(),
        AnalysisPresentation::Stereo(_) => report.channels.len() == 2,
        AnalysisPresentation::Surround51(_) => report.channels.len() == 6,
    };
    let duration = report.duration_secs.filter(|d| d.is_finite() && *d > 0.0);
    if !presentation.is_valid()
        || !valid_count
        || channel_ids != expected
        || duration.is_none()
        || !report.clip_threshold_dbfs.is_finite()
        || !imbalance_threshold_db.is_finite()
    {
        return Err(invalid());
    }
    let duration = duration.unwrap_or_default();
    let interval_json = |iv: &AudioChannelPeakInterval, key: &str| {
        let mut v = serde_json::json!({
            "start": iv.start_secs,
            "end": iv.end_secs.min(duration),
            "channel": iv.channel,
        });
        v[key] = iv.peak_dbfs.into();
        v
    };
    let intervals: Vec<Value> = report
        .channel_intervals
        .iter()
        .filter(|iv| iv.end_secs > iv.start_secs && iv.peak_dbfs.is_finite())
        .map(|iv| interval_json(iv, "peakDBFS"))
        .collect();
    let channels: Vec<Value> = report
        .channels
        .iter()
        .map(|c| serde_json::json!({
            "channel": c.channel,
            "peakDBFS": level_json(c.peak_dbfs),
            "rmsDBFS": level_json(c.rms_dbfs),
        }))
        .collect();
    let mut settings = serde_json::json!({
        "thresholdDBFS": report.clip_threshold_dbfs,
        "imbalanceThresholdDB": imbalance_threshold_db,
    });
    let mut result = serde_json::json!({
        "settings": Value::Null,
        "intervals": intervals,
        "channels": channels,
        "duration": duration,
    });
    if let Some(diff) = report.imbalance_db {
        // A silent channel next to an active one is an infinite difference in Swift.
        let silent = report.channels.iter().any(|c| c.rms_dbfs <= -120.0);
        result["imbalanceDB"] = if silent { "Infinity".into() } else { diff.into() };
    }
    if let Some(tp) = &report.true_peak {
        settings["truePeakThresholdDBTP"] = tp.threshold_dbtp.into();
        let tp_channels: Vec<Value> = tp
            .channel_peaks_dbtp
            .iter()
            .enumerate()
            .map(|(i, db)| serde_json::json!({ "channel": i + 1, "peakDBTP": level_json(*db) }))
            .collect();
        let tp_intervals: Vec<Value> = tp
            .channel_intervals
            .iter()
            .filter(|iv| iv.end_secs > iv.start_secs && iv.peak_dbfs.is_finite())
            .map(|iv| interval_json(iv, "peakDBTP"))
            .collect();
        result["truePeaks"] = serde_json::json!({
            "thresholdDBTP": tp.threshold_dbtp,
            "sourceSampleRate": tp.measurement_sample_rate / 4,
            "measurementSampleRate": tp.measurement_sample_rate,
            "windowSourceSamples": finite_or_null(tp.window_source_samples.map(|n| n as f64)),
            "method": "estimated_4x_libswresample_swr_filter64_cutoff0.97_no_certification",
            "channels": tp_channels,
            "intervals": tp_intervals,
        });
    }
    result["settings"] = settings;

    let true_peaks = report.true_peak.is_some();
    let mut semantics = serde_json::json!({
        "channelNumbering": if grouped { "one_based_presentation_channel_order" } else { "one_based_decoded_order" },
        "trackIndexing": "zero_based_audio_relative_matching_0:a:index",
        "timeUnit": "seconds",
        "timeline": "file_relative_including_initial_audio_offset",
        "duration": "end_of_decoded_audio_on_file_timeline",
        "peakUnit": "dBFS",
        "peakMeasurement": "source_sample_peak_not_intersample_true_peak",
        "windowSamples": finite_or_null(report.window_samples.map(|n| n as f64)),
        "intervalBoundaries": "analysis_windows_merged_per_channel_when_adjacent",
        "thresholdComparison": "greater_than_or_equal",
        "rmsMeasurement": if grouped {
            "unweighted_whole_presentation_sample_weighted_energy"
        } else {
            "unweighted_whole_track_sample_weighted_energy"
        },
        "imbalanceUnit": "dB",
        "imbalanceMeasurement": "maximum_minus_minimum_channel_rms",
        "unavailableImbalance": "omitted_for_mono_or_entirely_silent_audio",
        "negativeInfinity": "-Infinity_means_digital_silence",
        "positiveInfinity": "Infinity_means_silent_and_active_channels",
        "scope": if grouped {
            "complete_selected_source_presentation_independent_of_volume_mute_and_conversion_trims"
        } else {
            "complete_selected_source_track_independent_of_volume_mute_and_conversion_trims"
        },
    });
    if true_peaks {
        semantics["truePeakUnit"] = "dBTP".into();
        semantics["truePeakMeasurement"] =
            "estimated_continuous_4x_interpolation_zero_extended_edges_not_certified_BS1770".into();
    }
    let mut out = serde_json::json!({
        "schemaVersion": if true_peaks { 3 } else if grouped { 2 } else { 1 },
        "analysis": "source_sample_peaks_and_channel_balance",
        "sourceFileName": source_file_name,
        "timestamp": format_utc_iso8601(timestamp_secs),
        "presentation": presentation.context_json(true),
        "semantics": semantics,
        "result": result,
    });
    if let AnalysisPresentation::Track(i) = presentation {
        out["audioRelativeTrackIndex"] = i.into();
    }
    finish_report(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bitrate_packets_into_buckets_and_gop() {
        let json = r#"{
            "packets": [
                {"pts_time": "0.000", "size": "50000", "flags": "K_"},
                {"pts_time": "0.500", "size": "25000", "flags": "__"},
                {"pts_time": "1.000", "size": "60000", "flags": "K_"},
                {"pts_time": "1.500", "size": "15000", "flags": "__"},
                {"pts_time": "2.000", "size": "40000", "flags": "K_"}
            ]
        }"#;
        let report = parse_bitrate_packets_json(json, 1.0).unwrap();
        assert_eq!(report.total_packets, 5);
        assert_eq!(report.total_keyframes, 3);
        assert!((report.average_gop_secs.unwrap() - 1.0).abs() < 0.01);
        assert!(report.max_bps >= report.average_bps);
        assert!(report.buckets.len() >= 2);
    }

    #[test]
    fn parses_audio_peak_and_phase_metadata() {
        let peak_out = "\
frame:0 pts:0 pts_time:0.0
lavfi.astats.Overall.Peak_level=-6.5
lavfi.astats.Overall.RMS_level=-18.0
frame:1 pts:1000 pts_time:1.0
lavfi.astats.Overall.Peak_level=-0.1
lavfi.astats.Overall.RMS_level=-10.0
";
        let peak = parse_audio_peak_output(peak_out, -0.5).unwrap();
        assert_eq!(peak.samples.len(), 2);
        assert_eq!(peak.clipped_windows, 1);
        assert!((peak.max_peak_dbfs - (-0.1)).abs() < 0.01);

        let phase_out = "\
frame:0 pts:0 pts_time:0.0
lavfi.aphasemeter.phase=0.95
frame:1 pts:1000 pts_time:1.0
lavfi.aphasemeter.phase=-0.45
frame:2 pts:2000 pts_time:2.0
lavfi.aphasemeter.phase=-0.80
frame:3 pts:3000 pts_time:3.0
lavfi.aphasemeter.phase=0.85
";
        let phase = parse_audio_phase_output(phase_out, 0.0).unwrap();
        assert_eq!(phase.sample_count, 4);
        assert_eq!(phase.out_of_phase_intervals.len(), 1);
        assert!((phase.out_of_phase_intervals[0].start_secs - 1.0).abs() < 0.01);
        assert!((phase.out_of_phase_intervals[0].end_secs - 2.0).abs() < 0.01);
        assert!((phase.out_of_phase_percent - 50.0).abs() < 0.01);
    }

    #[test]
    fn parses_video_events_and_exports_edl_and_csv() {
        let stderr = "\
[blackdetect @ 0x1] black_start:0.000 black_end:1.250 black_duration:1.250
[freezedetect @ 0x2] lavfi.freezedetect.freeze_start: 3.500
[freezedetect @ 0x2] lavfi.freezedetect.freeze_end: 5.000
[scdet @ 0x3] lavfi.scd.mafd: 22.100, lavfi.scd.score: 48.500, lavfi.scd.time: 7.200
";
        let report = parse_video_events_stderr(stderr);
        assert_eq!(report.events.len(), 3);
        assert_eq!(report.count_kind(VideoEventKind::BlackFrame), 1);
        assert_eq!(report.count_kind(VideoEventKind::FreezeFrame), 1);
        assert_eq!(report.count_kind(VideoEventKind::SceneCut), 1);

        let edl = report.export_edl("TEST_EVENTS", 25.0);
        assert!(edl.contains("TITLE: TEST_EVENTS"));
        assert!(edl.contains("ResolveColorCyan"));
        let black_edl = report
            .export_edl_filtered("BLACK_ONLY", 25.0, Some(VideoEventKind::BlackFrame))
            .unwrap();
        assert!(black_edl.contains("Black 1"));
        assert!(black_edl.contains("\r\n"));
        assert!(report
            .export_edl_filtered("TOO_FAST", 120.0, None)
            .is_err());

        let black_json = report.export_black_semantic_json("clip.mov", "2026-01-01T00:00:00Z");
        assert!(black_json.contains("\"minimumDuration\""));
        assert!(black_json.contains("\"pictureBlackRatio\""));
        assert!(black_json.contains("\"pixelThreshold\""));
        let scene_json = report.export_scene_cut_semantic_json("clip.mov", "2026-01-01T00:00:00Z");
        assert!(scene_json.contains("\"threshold\""));

        let csv = report.export_csv(25.0);
        assert!(csv.contains("Scene Cut"));
    }

    #[test]
    fn bitrate_analysis_preserves_nonzero_pts_origin_and_long_durations() {
        let json = r#"{"packets":[
            {"pts_time":"36000.0","size":"125000","flags":"K_"},
            {"pts_time":"36000.5","size":"125000","flags":"__"},
            {"pts_time":"36001.5","size":"125000","flags":"K_"}
        ]}"#;
        let report = parse_bitrate_packets_json(json, 1.0).unwrap();
        assert!(report.duration_secs < 5.0);
        assert!(report.average_bps > 1_000_000);

        let long_json = r#"{"packets":[
            {"pts_time":"0.0","size":"100000","flags":"K_"},
            {"pts_time":"7200.0","size":"100000","flags":"K_"},
            {"pts_time":"7201.0","size":"100000","flags":"__"}
        ]}"#;
        let long_report = parse_bitrate_packets_json(long_json, 1.0).unwrap();
        assert!(long_report.buckets.len() <= 3_600);
        assert!(long_report.max_bps < 1_000_000);
    }

    #[test]
    fn html_sparkline_ignores_non_finite_psnr_and_edl_sanitizes_title() {
        let report = CombinedAnalyticsReport {
            quality: Some(VideoQualityMetrics {
            psnr_avg: Some(45.0),
            frame_samples: vec![
                crate::QualityFrameSample {
                    frame_index: 1,
                    time_secs: Some(0.0),
                    psnr: Some(42.0),
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                },
                crate::QualityFrameSample {
                    frame_index: 2,
                    time_secs: Some(0.04),
                    psnr: Some(f64::INFINITY),
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                },
                crate::QualityFrameSample {
                    frame_index: 3,
                    time_secs: Some(0.08),
                    psnr: Some(48.0),
                    ssim: None,
                    vmaf: None,
                    ssimulacra2: None,
                },
            ],
            ..Default::default()
        }),
            ..Default::default()
        };
        let html = report.to_html();
        assert!(!html.contains("NaN"), "HTML sparkline emitted NaN");

        let evs = VideoEventReport::default();
        let edl = evs.export_edl("Reel 1\r\nInjected|Pipe", 25.0);
        assert!(edl.starts_with("TITLE: Reel 1  Injected/Pipe\r\n"));
    }

    #[test]
    fn vmaf_model_keys_migrate_and_round_trip() {
        assert_eq!(VmafModel::from_key("default"), VmafModel::V1_0_16);
        assert_eq!(VmafModel::from_key("4k"), VmafModel::V1_0_16Uhd);
        assert_eq!(VmafModel::from_key("phone"), VmafModel::V1_0_16Phone);
        assert_eq!(VmafModel::from_key(""), VmafModel::V1_0_16);
        assert_eq!(VmafModel::from_key("bogus"), VmafModel::V1_0_16);
        for m in VmafModel::ALL {
            assert_eq!(VmafModel::from_key(m.version()), m);
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(json, format!("\"{}\"", m.version()));
            assert_eq!(serde_json::from_str::<VmafModel>(&json).unwrap(), m);
        }
        assert_eq!(canonical_vmaf_model_key("4k"), "vmaf_v1.0.16_1d5h_2160");
        assert!(VmafModel::V1_0_16PhoneHfr.uses_v1_features());
        assert!(!VmafModel::V0_6_1Neg.uses_v1_features());
        assert_eq!(
            VmafModel::V1_0_16UhdHfr.fallback_chain(),
            vec![VmafModel::V1_0_16UhdHfr, VmafModel::Uhd4kV0_6_1, VmafModel::V0_6_1]
        );
        assert_eq!(VmafModel::V0_6_1.fallback_chain(), vec![VmafModel::V0_6_1]);
    }

    #[test]
    fn vmaf_setting_deserializer_migrates_legacy_keys() {
        #[derive(Deserialize)]
        struct S {
            #[serde(deserialize_with = "deserialize_vmaf_model_key")]
            model: String,
        }
        let s: S = serde_json::from_str(r#"{"model":"phone"}"#).unwrap();
        assert_eq!(s.model, "vmaf_v1.0.16_5d0h");
        let s: S = serde_json::from_str(r#"{"model":"vmaf_v0.6.1neg"}"#).unwrap();
        assert_eq!(s.model, "vmaf_v0.6.1neg");
    }

    #[test]
    fn source_range_from_trim_and_input_args() {
        assert_eq!(QualitySourceRange::from_trim(None, None), None);
        assert_eq!(QualitySourceRange::from_trim(Some(0.0), None), None);
        let r = QualitySourceRange::from_trim(Some(2.5), Some(10.0)).unwrap();
        assert_eq!(r.duration(), Some(7.5));
        assert!(r.is_valid() && !r.is_full());
        assert_eq!(r.input_args(), vec!["-ss", "2.500000", "-t", "7.500000"]);
        let tail = QualitySourceRange::from_trim(None, Some(4.0)).unwrap();
        assert_eq!(tail.input_args(), vec!["-t", "4.000000"]);
        // An end before the start is dropped instead of producing a negative duration.
        let bad = QualitySourceRange::from_trim(Some(5.0), Some(3.0)).unwrap();
        assert_eq!(bad.end, None);
        assert!(QualitySourceRange::default().input_args().is_empty());
    }

    #[test]
    fn timing_warnings_match_swift_rules() {
        let src = QualityTiming { duration: Some(20.0), frame_rate: Some(25.0), frame_count: Some(500) };
        let enc_ok = QualityTiming { duration: Some(7.5), frame_rate: Some(25.0), frame_count: None };
        let range = QualitySourceRange { start: 2.5, end: Some(10.0) };
        assert!(quality_timing_warnings(Some(&src), Some(&enc_ok), &range).is_empty());

        let enc_long = QualityTiming { duration: Some(20.0), frame_rate: Some(29.97), frame_count: Some(499) };
        let w = quality_timing_warnings(Some(&src), Some(&enc_long), &range);
        assert!(w.iter().any(|m| m.contains("encoded duration differ")));
        assert!(w.iter().any(|m| m.contains("Frame rates differ")));
        // Frame counts are only compared for full-length comparisons.
        assert!(!w.iter().any(|m| m.contains("frame counts")));
        let w = quality_timing_warnings(Some(&src), Some(&enc_long), &QualitySourceRange::default());
        assert!(w.iter().any(|m| m.contains("(500 versus 499)")));

        let w = quality_timing_warnings(None, Some(&enc_ok), &range);
        assert!(w.iter().any(|m| m.contains("incomplete")));
    }

    #[test]
    fn comparison_summary_mentions_range_and_model() {
        let c = QualityComparison {
            compare_at_source_res: false,
            width: Some(1920),
            height: Some(1080),
            source_range: QualitySourceRange { start: 2.5, end: Some(10.0) },
            vmaf_model: Some(VmafModel::V1_0_16),
            ..Default::default()
        };
        let s = c.summary();
        assert!(s.starts_with("Encoded resolution (1920 × 1080)"), "{s}");
        assert!(s.contains("source start 2.5s, end 10s"), "{s}");
        assert!(s.contains("vmaf_v1.0.16_3d0h (YUV 4:2:0 10-bit before scaling)"), "{s}");
    }

    #[test]
    fn merging_quality_metrics_keeps_earlier_results() {
        let sample = |i: usize, psnr: Option<f64>, vmaf: Option<f64>| crate::QualityFrameSample {
            frame_index: i,
            time_secs: Some(i as f64 / 25.0),
            psnr,
            ssim: None,
            vmaf,
            ssimulacra2: None,
        };
        let mut base = VideoQualityMetrics {
            psnr_avg: Some(41.0),
            psnr_y: Some(43.0),
            ssim_all: Some(0.98),
            frame_samples: vec![sample(0, Some(40.0), None), sample(2, Some(42.0), None)],
            comparison: Some(QualityComparison {
                warnings: vec!["a".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let extra = VideoQualityMetrics {
            vmaf: Some(95.0),
            frame_samples: vec![sample(0, None, Some(94.0)), sample(1, None, Some(96.0))],
            comparison: Some(QualityComparison {
                vmaf_model: Some(VmafModel::V1_0_16),
                warnings: vec!["a".into(), "b".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        base.merge_from(extra);
        assert_eq!(base.psnr_avg, Some(41.0));
        assert_eq!(base.psnr_y, Some(43.0));
        assert_eq!(base.ssim_all, Some(0.98));
        assert_eq!(base.vmaf, Some(95.0));
        let idx: Vec<usize> = base.frame_samples.iter().map(|s| s.frame_index).collect();
        assert_eq!(idx, vec![0, 1, 2]);
        assert_eq!(base.frame_samples[0].psnr, Some(40.0));
        assert_eq!(base.frame_samples[0].vmaf, Some(94.0));
        let c = base.comparison.unwrap();
        assert_eq!(c.vmaf_model, Some(VmafModel::V1_0_16));
        assert_eq!(c.warnings, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn bitrate_report_rebases_packets_and_rewindows_without_rescanning() {
        let pkt = |secs: f64, bytes: u64, keyframe: bool| BitratePacket { secs, bytes, keyframe };
        // A trimmed encode whose PTS start at 10 s: 25 fps, 3 s, 1,000 bytes per frame,
        // a keyframe every second.
        let packets: Vec<BitratePacket> = (0..75)
            .rev()
            .map(|i| pkt(10.0 + i as f64 * 0.04, 1_000, i % 25 == 0))
            .collect();
        let report = BitrateAnalysisReport::from_packets(packets, Some(10.0 + 75.0 * 0.04), 1.0)
            .expect("packets give a report");
        assert!((report.duration_secs - 3.0).abs() < 1e-9);
        assert_eq!(report.packets.first().map(|p| p.secs), Some(0.0), "rebased and sorted");
        assert_eq!(report.total_bytes, 75_000);
        assert_eq!(report.average_bps, 200_000);
        assert_eq!(report.buckets.len(), 3);
        assert!(report.buckets.iter().all(|b| b.bitrate_bps == 200_000));
        assert_eq!(report.keyframe_interval_label(), "1.00 s");

        // Changing the window re-buckets the kept packets; the short last window is divided
        // by its own length.
        let mut wide = report.clone();
        wide.set_window(2.0);
        assert_eq!(wide.window_secs, 2.0);
        assert_eq!(wide.buckets.len(), 2);
        assert_eq!(wide.buckets[1].duration_secs, 1.0);
        assert_eq!(wide.buckets[1].bitrate_bps, 200_000);
        assert_eq!((wide.min_bps, wide.max_bps), (200_000, 200_000));
        assert_eq!(wide.bitrate_at(2.5), Some(200_000));
        assert_eq!(wide.bitrate_at(3.0), None);

        // Without packet durations the stream is extended by the mean packet interval.
        let bare = BitrateAnalysisReport::from_packets(
            vec![pkt(0.0, 10, true), pkt(1.0, 10, true), pkt(2.0, 10, true)],
            None,
            1.0,
        )
        .unwrap();
        assert!((bare.duration_secs - 3.0).abs() < 1e-9);
        assert_eq!(bare.keyframe_interval_label(), "Every frame");

        // A report loaded from JSON has no packets and keeps its buckets.
        let mut loaded: BitrateAnalysisReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert!(loaded.packets.is_empty());
        loaded.set_window(2.0);
        assert_eq!(loaded.buckets.len(), 3);
        assert!(BitrateAnalysisReport::from_packets(Vec::new(), None, 1.0).is_none());
    }

    #[test]
    fn audio_peak_parser_reports_channel_levels_imbalance_and_rate() {
        let out = "frame:0    pts:0       pts_time:0
lavfi.astats.1.Peak_level=-6.0
lavfi.astats.1.RMS_level=-20.0
lavfi.astats.2.Peak_level=-12.0
lavfi.astats.2.RMS_level=-26.0
lavfi.astats.Overall.Peak_level=-6.0
lavfi.astats.Overall.RMS_level=-22.0
frame:1    pts:12000   pts_time:0.25
lavfi.astats.1.Peak_level=-3.0
lavfi.astats.1.RMS_level=-20.0
lavfi.astats.2.Peak_level=-inf
lavfi.astats.2.RMS_level=-inf
lavfi.astats.Overall.Peak_level=-3.0
lavfi.astats.Overall.RMS_level=-23.0
";
        let report = parse_audio_peak_output(out, -4.0).unwrap();
        assert_eq!(report.sample_rate, Some(48_000));
        assert_eq!(report.channels.len(), 2);
        assert_eq!(report.channels[0].peak_dbfs, -3.0);
        assert!((report.channels[0].rms_dbfs + 20.0).abs() < 1e-9);
        assert_eq!(report.channels[1].peak_dbfs, -12.0);
        // Energy mean of -26 dB and silence is about 3 dB lower.
        assert!((report.channels[1].rms_dbfs + 29.01).abs() < 0.01, "{}", report.channels[1].rms_dbfs);
        assert!((report.imbalance_db.unwrap() - 9.01).abs() < 0.01);
        assert_eq!(report.clipped_intervals.len(), 1, "-3 dBFS window is over -4");

        let tp = AudioTruePeakResult::from_oversampled(&report, -4.0, 192_000);
        assert_eq!(tp.channel_peaks_dbtp, vec![-3.0, -12.0]);
        assert_eq!(tp.max_dbtp, -3.0);

        let mono = "frame:0 pts:0 pts_time:0
lavfi.astats.1.Peak_level=-6.0
lavfi.astats.1.RMS_level=-20.0
lavfi.astats.Overall.Peak_level=-6.0
lavfi.astats.Overall.RMS_level=-20.0
";
        let report = parse_audio_peak_output(mono, -1.0).unwrap();
        assert_eq!(report.imbalance_db, None, "one channel has nothing to compare");
        assert_eq!(report.sample_rate, None, "no timestamp after zero");
    }

    #[test]
    fn audio_peak_parser_merges_adjacent_windows_per_channel() {
        let out = "frame:0    pts:0       pts_time:0
lavfi.astats.1.Peak_level=-0.5
lavfi.astats.2.Peak_level=-9.0
lavfi.astats.Overall.Number_of_samples=12000.000000
lavfi.astats.Overall.Peak_level=-0.5
frame:1    pts:12000   pts_time:0.25
lavfi.astats.1.Peak_level=-0.2
lavfi.astats.2.Peak_level=-0.8
lavfi.astats.Overall.Number_of_samples=12000.000000
lavfi.astats.Overall.Peak_level=-0.2
frame:2    pts:24000   pts_time:0.5
lavfi.astats.1.Peak_level=-6.0
lavfi.astats.2.Peak_level=-0.9
lavfi.astats.Overall.Number_of_samples=4800.000000
lavfi.astats.Overall.Peak_level=-0.9
";
        let report = parse_audio_peak_output(out, -1.0).unwrap();
        assert_eq!(report.window_samples, Some(12_000));
        assert!((report.duration_secs.unwrap() - 0.6).abs() < 1e-9, "short last window");
        let runs: Vec<(usize, f64, f64, f64)> = report
            .channel_intervals
            .iter()
            .map(|iv| (iv.channel, iv.start_secs, iv.end_secs, iv.peak_dbfs))
            .collect();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0], (1, 0.0, 0.5, -0.2), "channel 1 over for two windows");
        assert_eq!(runs[1].0, 2);
        assert_eq!((runs[1].1, runs[1].3), (0.25, -0.8));
        assert!((runs[1].2 - 0.6).abs() < 1e-9);
    }

    #[test]
    fn channel_peak_runs_use_integer_pts_when_pts_time_is_coarse() {
        // FFmpeg before 7.1 prints pts_time with six significant digits: past 1000 s at
        // 44.1 kHz the printed starts no longer meet the previous window's computed end.
        let mut out = String::new();
        for i in 0..10u64 {
            let pts = 44_100 * 1007 + i * 12_000;
            let coarse = format!("{:.2}", pts as f64 / 44_100.0);
            out.push_str(&format!(
                "frame:{i} pts:{pts} pts_time:{coarse}\n\
                 lavfi.astats.1.Peak_level=-0.2\n\
                 lavfi.astats.Overall.Peak_level=-0.2\n\
                 lavfi.astats.Overall.Number_of_samples=12000.000000\n"
            ));
        }
        let report = parse_audio_peak_output(&out, -1.0).expect("report");
        assert_eq!(report.sample_rate, Some(44_100));
        assert_eq!(report.channel_intervals.len(), 1, "one run across ten adjacent windows");
        let run = &report.channel_intervals[0];
        assert!((run.start_secs - 1007.0).abs() < 1e-9);
        assert!((run.end_secs - (1007.0 + 120_000.0 / 44_100.0)).abs() < 1e-9);
        assert_eq!(report.source_samples, Some(120_000));
    }

    #[test]
    fn bitrate_windows_ignore_rounding_in_the_duration() {
        // 75 frames at 25 fps from a 1.4 s start: (last pts + duration) − origin comes out as
        // 3.0000000000000004, which must not add an empty seventh 0.5 s window.
        let packets: Vec<BitratePacket> = (0..75)
            .map(|i| BitratePacket { secs: 1.4 + i as f64 * 0.04, bytes: 1_000, keyframe: i == 0 })
            .collect();
        let end = 1.4 + 74.0 * 0.04 + 0.04;
        let mut report = BitrateAnalysisReport::from_packets(packets, Some(end), 0.5).expect("report");
        report.duration_secs = 3.0000000000000004;
        report.set_window(0.5);
        assert_eq!(report.buckets.len(), 6);
        assert!(report.min_bps > 0, "no empty trailing window");
    }

    fn peak_report_fixture(channels: usize) -> AudioPeakReport {
        AudioPeakReport {
            clip_threshold_dbfs: -1.0,
            channels: (1..=channels)
                .map(|channel| AudioChannelLevel { channel, peak_dbfs: -0.5, rms_dbfs: if channel == 2 { -120.0 } else { -20.0 } })
                .collect(),
            imbalance_db: (channels > 1).then_some(100.0),
            channel_intervals: vec![AudioChannelPeakInterval { channel: 1, start_secs: 0.0, end_secs: 0.25, peak_dbfs: -0.5 }],
            duration_secs: Some(0.6),
            window_samples: Some(12_000),
            ..Default::default()
        }
    }

    #[test]
    fn peak_report_json_follows_swift_schema_versions() {
        let report = peak_report_fixture(1);
        let json = audio_peak_report_json(&report, AnalysisPresentation::Track(2), 6.0, "a.wav", 0).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["analysis"], "source_sample_peaks_and_channel_balance");
        assert_eq!(v["audioRelativeTrackIndex"], 2);
        assert_eq!(v["timestamp"], "1970-01-01T00:00:00Z");
        assert_eq!(v["presentation"]["type"], "track");
        assert_eq!(v["presentation"]["channelLayout"], "source_track_layout");
        assert_eq!(v["result"]["settings"]["thresholdDBFS"], -1.0);
        assert!(v["result"]["settings"].get("truePeakThresholdDBTP").is_none());
        assert!(v["result"].get("imbalanceDB").is_none(), "mono has no channel difference");
        assert_eq!(v["result"]["intervals"][0]["peakDBFS"], -0.5);
        assert_eq!(v["result"]["duration"], 0.6);
        assert_eq!(v["semantics"]["windowSamples"], 12000.0);
        assert!(v["semantics"].get("truePeakUnit").is_none());
        // Keys come out sorted, as Swift's `.sortedKeys`.
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);

        let mut stereo = peak_report_fixture(2);
        let json = audio_peak_report_json(&stereo, AnalysisPresentation::Stereo([0, 1]), 6.0, "a.wav", 0).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 2);
        assert!(v.get("audioRelativeTrackIndex").is_none());
        assert_eq!(v["presentation"]["channelOrder"], serde_json::json!(["FL", "FR"]));
        assert_eq!(v["result"]["channels"][1]["rmsDBFS"], "-Infinity");
        assert_eq!(v["result"]["imbalanceDB"], "Infinity");

        stereo.true_peak = Some(AudioTruePeakResult {
            threshold_dbtp: -1.0,
            max_dbtp: 0.4,
            measurement_sample_rate: 192_000,
            channel_peaks_dbtp: vec![0.4, -120.0],
            intervals: Vec::new(),
            channel_intervals: vec![AudioChannelPeakInterval { channel: 1, start_secs: 0.0, end_secs: 0.25, peak_dbfs: 0.4 }],
            window_source_samples: Some(12_000),
        });
        let json = audio_peak_report_json(&stereo, AnalysisPresentation::Stereo([0, 1]), 6.0, "a.wav", 0).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 3);
        assert_eq!(v["result"]["settings"]["truePeakThresholdDBTP"], -1.0);
        assert_eq!(v["result"]["truePeaks"]["sourceSampleRate"], 48_000);
        assert_eq!(v["result"]["truePeaks"]["channels"][1]["peakDBTP"], "-Infinity");
        assert_eq!(v["result"]["truePeaks"]["intervals"][0]["peakDBTP"], 0.4);
        assert_eq!(v["semantics"]["truePeakUnit"], "dBTP");

        // A stereo presentation needs two channels, and a report needs a duration.
        assert!(audio_peak_report_json(&report, AnalysisPresentation::Stereo([0, 1]), 6.0, "a", 0).is_err());
        let no_duration = AudioPeakReport { duration_secs: None, ..peak_report_fixture(1) };
        assert!(audio_peak_report_json(&no_duration, AnalysisPresentation::Track(0), 6.0, "a", 0).is_err());
    }

    #[test]
    fn loudness_and_silence_reports_follow_swift_schema() {
        use crate::loudness::LoudnessReading;
        let m = LoudnessMeasurement {
            input_i: -23.0,
            input_tp: f64::NEG_INFINITY,
            input_lra: 4.0,
            input_thresh: -33.0,
            target_offset: 0.0,
            timeline: Vec::new(),
            levels: Vec::new(),
            readings: vec![
                LoudnessReading { seconds: 0.0, momentary_lufs: None, short_term_lufs: None, peak_dbfs: Some(-6.0), rms_dbfs: Some(-9.0) },
                LoudnessReading { seconds: 0.1, momentary_lufs: Some(-20.0), short_term_lufs: None, peak_dbfs: None, rms_dbfs: None },
            ],
        };
        let surround = AnalysisPresentation::Surround51([0, 1, 2, 3, 4, 5]);
        let json = loudness_report_json(&[(AnalysisPresentation::Track(0), &m), (surround, &m)], "a.mov", 86_461).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["analysis"], "whole_program_loudness");
        assert_eq!(v["timestamp"], "1970-01-02T00:01:01Z");
        assert_eq!(v["results"].as_array().unwrap().len(), 2);
        assert_eq!(v["results"][0]["maximumTruePeakDBTP"], Value::Null);
        assert_eq!(v["results"][0]["samples"][0]["momentaryLUFS"], Value::Null);
        assert_eq!(v["results"][0]["samples"][1]["momentaryLUFS"], -20.0);
        assert_eq!(v["results"][1]["presentation"]["type"], "surround51");
        assert!(v["results"][1]["presentation"].get("channelLayout").is_none());
        assert!(loudness_report_json(&[(AnalysisPresentation::Track(0), &m), (AnalysisPresentation::Track(0), &m)], "a", 0).is_err(), "duplicate programs");
        assert!(loudness_report_json(&[(AnalysisPresentation::Stereo([1, 1]), &m)], "a", 0).is_err(), "repeated track");

        let intervals = vec![
            SilenceInterval { start: 1.0, end: Some(2.5), duration: Some(1.5) },
            SilenceInterval { start: 5.0, end: None, duration: None },
        ];
        let json = silence_report_json(AnalysisPresentation::Stereo([2, 3]), -50.0, 1.0, &intervals, "a.mov", 0).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["analysis"], "source_sample_silence");
        assert_eq!(v["presentation"]["channelLayout"], "stereo");
        assert_eq!(v["result"]["presentation"], serde_json::json!({ "stereo": { "left": 2, "right": 3 } }));
        assert_eq!(v["result"]["settings"]["thresholdDBFS"], -50.0);
        assert_eq!(v["result"]["intervals"].as_array().unwrap().len(), 1, "open interval left out");
        assert_eq!(v["result"]["intervals"][0]["duration"], 1.5);
    }

    #[test]
    fn phase_scope_bins_mid_and_side_and_measures_folddown() {
        let mut acc = PhaseScopeAccumulator::new();
        // Matching channels: side is 0 (centre column), mid spans the rows.
        acc.push(0.5, 0.5);
        acc.push(-1.0, -1.0);
        let scope = acc.scope();
        assert_eq!(scope.bins.len(), 33 * 33);
        assert_eq!(scope.bins[24 * 33 + 16], 1, "mid 0.5 -> row 24, side 0 -> column 16");
        assert_eq!(scope.bins[16], 1, "mid -1 -> row 0");
        assert_eq!(acc.mono_folddown_db(), Some(0.0), "identical channels fold down without loss");

        let mut inverted = PhaseScopeAccumulator::new();
        inverted.push(0.5, -0.5);
        assert_eq!(inverted.scope().bins[16 * 33 + 24], 1, "opposite polarity lies on the side axis");
        assert_eq!(inverted.mono_folddown_db(), Some(f64::NEG_INFINITY));

        let mut hot = PhaseScopeAccumulator::new();
        hot.push(1.5, 1.5);
        assert_eq!(hot.scope().clipped_samples, 1);
        assert_eq!(hot.scope().bins[32 * 33 + 16], 1, "clamped to the top edge");
        assert_eq!(PhaseScopeAccumulator::new().mono_folddown_db(), None, "silence");

        let mut bytes = Vec::new();
        for v in [0.25f32, 0.25, 0.5] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let mut streamed = PhaseScopeAccumulator::new();
        assert_eq!(streamed.push_f32le_stereo(&bytes), 8, "half a frame waits for more bytes");
        assert_eq!(streamed.sample_count(), 1);
    }

    #[test]
    fn phase_windows_and_report_follow_swift_schema() {
        let mut acc = PhaseScopeAccumulator::new();
        // 1.5 windows of identical channels, then silence in the right channel.
        for i in 0..7_200u32 {
            let v = ((i % 100) as f64 / 100.0) - 0.5;
            acc.push(v, if i < 4_800 { v } else { 0.0 });
        }
        let totals = acc.totals();
        let windows = acc.finish_windows(48_000);
        assert_eq!(windows.windows.len(), 2);
        assert_eq!(windows.windows[0].sample_count, 4_800);
        assert_eq!(windows.windows[1].sample_count, 2_400);
        assert_eq!(windows.windows[0].correlation(), Some(1.0));
        assert_eq!(windows.windows[1].correlation(), None, "silent right channel");
        assert!((windows.windows[1].mono_folddown_db().unwrap() + 3.0103).abs() < 1e-3);
        assert_eq!(acc.totals(), totals, "closing the last window keeps the totals");

        let report = AudioPhaseReport {
            scope: Some(acc.scope()),
            windows: Some(windows),
            ..Default::default()
        };
        let json = audio_phase_report_json(&report, AnalysisPresentation::Stereo([0, 1]), "clip.mov", 0).unwrap();
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["analysis"], "source_stereo_phase_analysis");
        assert_eq!(v["presentation"]["type"], "stereo");
        assert_eq!(v["presentation"]["channelOrder"], serde_json::json!(["L", "R"]));
        assert_eq!(v["result"]["presentation"]["stereo"]["right"], 1);
        assert_eq!(v["result"]["windowSourceSamples"], 4_800);
        assert_eq!(v["result"]["windows"][1]["start"], 0.1);
        assert_eq!(v["result"]["windows"][1]["end"], 0.15);
        assert!(v["result"]["windows"][1]["measurement"]["correlation"].is_null());
        assert_eq!(v["result"]["totals"]["sampleCount"], 7_200);
        assert_eq!(v["result"]["duration"], 0.15);
        assert_eq!(v["result"]["scope"]["bins"].as_array().unwrap().len(), 33 * 33);

        // Inverted channels cancel to "-Infinity"; 5.1 and saved reports can't be exported.
        let mut inverted = PhaseEnergySums::default();
        inverted.push(0.5, -0.5, 0.0, 0.5);
        assert_eq!(inverted.json()["monoFoldDownDeltaDB"], "-Infinity");
        assert!(audio_phase_report_json(&report, AnalysisPresentation::Surround51([0, 1, 2, 3, 4, 5]), "c", 0).is_err());
        let saved: AudioPhaseReport = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert!(saved.windows.is_none());
        assert!(audio_phase_report_json(&saved, AnalysisPresentation::Track(0), "c", 0).is_err());
    }

    #[test]
    fn bitrate_window_choices_match_swift() {
        assert_eq!(bitrate_window_choices(0.0), BITRATE_WINDOW_CHOICES.to_vec());
        assert_eq!(bitrate_window_choices(3_600.0), vec![1.0, 2.0, 5.0, 10.0, 30.0, 60.0]);
        assert_eq!(bitrate_window_choices(1_000_000.0), vec![60.0]);
        assert_eq!(automatic_bitrate_window(10.0), 0.5);
        assert_eq!(automatic_bitrate_window(3_600.0), 5.0);
        assert_eq!(automatic_bitrate_window(100_000.0), 100.0);
        assert_eq!(automatic_bitrate_window(f64::NAN), 1.0);
    }

    #[test]
    fn legacy_vmaf_setting_loads_as_v1_model_key() {
        let legacy: crate::settings::AppSettings =
            toml::from_str("analytics_vmaf_model = \"4k\"\n").expect("legacy TOML parses");
        assert_eq!(legacy.analytics_vmaf_model, "vmaf_v1.0.16_1d5h_2160");
        let fresh: crate::settings::AppSettings = toml::from_str("").expect("empty TOML parses");
        assert_eq!(fresh.analytics_vmaf_model, "vmaf_v1.0.16_3d0h");
    }

    #[test]
    fn video_event_timecodes_and_edl_start_at_source_timecode() {
        let mut report = VideoEventReport {
            events: vec![
                VideoEvent { kind: VideoEventKind::BlackFrame, start_secs: 2.0, end_secs: Some(3.0), score: None },
                VideoEvent { kind: VideoEventKind::SceneCut, start_secs: 4.0, end_secs: None, score: Some(33.0) },
            ],
            frame_rate: Some(25.0),
            start_timecode: Some("01:00:00:00".into()),
            ..Default::default()
        };
        assert_eq!(report.display_timecode(2.0, 30.0), "01:00:02:00");
        let edl = report.export_edl_filtered("T", report.effective_fps(30.0), None).unwrap();
        assert!(edl.contains("01:00:02:00 01:00:03:00 01:00:02:00 01:00:03:00"), "{edl}");
        assert!(edl.contains("01:00:04:00 01:00:04:01"), "{edl}");
        assert!(report.export_csv(25.0).contains(",01:00:02:00,"));

        // Drop-frame start timecode keeps drop-frame counting.
        report.frame_rate = Some(29.97);
        report.start_timecode = Some("01:00:00;00".into());
        assert_eq!(report.display_timecode(60.0, 25.0), "01:00:59;28");
        let edl = report.export_edl_filtered("T", 29.97, None).unwrap();
        assert!(edl.contains("FCM: DROP FRAME"), "{edl}");

        // No start timecode: times count from zero as before.
        report.start_timecode = None;
        report.frame_rate = None;
        assert_eq!(report.display_timecode(2.0, 25.0), "00:00:02:00");
        let edl = report.export_edl_filtered("T", 25.0, None).unwrap();
        assert!(edl.contains("00:00:02:00 00:00:03:00"), "{edl}");

        // Invalid timecodes are ignored; offsets past midnight are rejected.
        report.start_timecode = Some("not a tc".into());
        assert_eq!(report.display_timecode(2.0, 25.0), "00:00:02:00");
        report.start_timecode = Some("23:59:59:00".into());
        assert!(report.export_edl_filtered("T", 25.0, None).is_err());
    }
}
