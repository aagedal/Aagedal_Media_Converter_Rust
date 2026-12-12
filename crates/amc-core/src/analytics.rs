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
    })
}

/// Windowed audio peak & RMS summary (ported from Swift `AudioPeakAnalysisService.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioPeakSample {
    pub time_secs: f64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioPeakReport {
    pub max_peak_dbfs: f64,
    pub mean_rms_dbfs: f64,
    pub clipped_windows: usize,
    pub clip_threshold_dbfs: f64,
    pub samples: Vec<AudioPeakSample>,
}

/// Parses FFmpeg `astats=metadata=1:reset=1,ametadata=print:file=-` output lines into peak/RMS samples.
pub fn parse_audio_peak_output(output: &str, clip_threshold_dbfs: f64) -> Option<AudioPeakReport> {
    let mut samples = Vec::new();
    let mut cur_time: Option<f64> = None;
    let mut cur_peak: Option<f64> = None;
    let mut cur_rms: Option<f64> = None;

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
        if let Some(rest) = line.split("pts_time:").nth(1) {
            flush(&mut cur_time, &mut cur_peak, &mut cur_rms, &mut samples);
            let tok = rest.split_whitespace().next().unwrap_or("");
            cur_time = tok.parse::<f64>().ok();
        } else if let Some(val) = line.strip_prefix("lavfi.astats.Overall.Peak_level=") {
            cur_peak = parse_db_value(val);
        } else if let Some(val) = line.strip_prefix("lavfi.astats.Overall.RMS_level=") {
            cur_rms = parse_db_value(val);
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

    Some(AudioPeakReport {
        max_peak_dbfs,
        mean_rms_dbfs,
        clipped_windows,
        clip_threshold_dbfs,
        samples,
    })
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

    Some(AudioPhaseReport {
        average_phase: sum / points.len() as f64,
        min_phase: min_p,
        max_phase: max_p,
        sample_count: points.len(),
        out_of_phase_intervals: intervals,
        out_of_phase_percent: (bad_count as f64 / points.len() as f64) * 100.0,
        samples,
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoEventReport {
    pub events: Vec<VideoEvent>,
}

impl VideoEventReport {
    pub fn count_kind(&self, kind: VideoEventKind) -> usize {
        self.events.iter().filter(|e| e.kind == kind).count()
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
                format_timecode(ev.start_secs, rate),
                score_str,
            ));
        }
        out
    }

    /// Exports detected video events as a CMX 3600 DaVinci Resolve marker EDL.
    /// Events landing on the exact same video frame are coalesced because Resolve keeps only one
    /// marker per frame (ported from Swift `VideoEventExport.swift`).
    pub fn export_edl(&self, title: &str, fps: f64) -> String {
        let rate = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            25.0
        };
        struct CoalescedMarker {
            frame: i64,
            start_secs: f64,
            end_secs: f64,
            color: &'static str,
            labels: Vec<String>,
        }
        let mut coalesced: Vec<CoalescedMarker> = Vec::new();
        for ev in &self.events {
            let frame = (ev.start_secs * rate).round() as i64;
            let end_secs = ev.end_secs.unwrap_or(ev.start_secs + (1.0 / rate));
            let color = match ev.kind {
                VideoEventKind::BlackFrame => "ResolveColorRed",
                VideoEventKind::FreezeFrame => "ResolveColorYellow",
                VideoEventKind::SceneCut => "ResolveColorCyan",
            };
            let label = match (ev.kind, ev.score) {
                (VideoEventKind::SceneCut, Some(sc)) => format!("Scene Cut ({sc:.1})"),
                (VideoEventKind::BlackFrame, _) if ev.duration_secs() > 0.0 => {
                    format!("Black ({:.2}s)", ev.duration_secs())
                }
                (VideoEventKind::FreezeFrame, _) if ev.duration_secs() > 0.0 => {
                    format!("Freeze ({:.2}s)", ev.duration_secs())
                }
                _ => ev.kind.label().to_string(),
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

        let mut out = format!("TITLE: {title}\nFCM: NON-DROP FRAME\n\n");
        for (idx, m) in coalesced.iter().enumerate() {
            let tc_in = format_timecode(m.start_secs, rate);
            let tc_out = format_timecode(m.end_secs, rate);
            let duration_frames = (((m.end_secs - m.start_secs) * rate).round() as i64).max(1);
            out.push_str(&format!(
                "{:03}  001      V     C        {tc_in} {tc_out} {tc_in} {tc_out}\n",
                idx + 1
            ));
            out.push_str(&format!(
                " |C:{} |M:{} |D:{duration_frames}\n\n",
                m.color,
                m.labels.join(" / ")
            ));
        }
        out
    }

    /// Exports black-frame detection intervals in Swift `VideoEventExport` schemaVersion 1 JSON.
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
    VideoEventReport { events }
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
                "- Max Peak: {:.2} dBFS | Mean RMS: {:.2} dBFS | Clipped windows (>= {:.1} dBFS): {}\n\n",
                p.max_peak_dbfs, p.mean_rms_dbfs, p.clip_threshold_dbfs, p.clipped_windows
            ));
        }
        if let Some(ph) = &self.audio_phase {
            md.push_str("## Audio Stereo Phase\n");
            md.push_str(&format!(
                "- Avg Correlation: {:+.3} | Min: {:+.3} | Out-of-phase: {:.1}% ({} interval(s))\n\n",
                ph.average_phase,
                ph.min_phase,
                ph.out_of_phase_percent,
                ph.out_of_phase_intervals.len()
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
            md.push_str(&format!("- Verdict: {}\n\n", q.quality_verdict()));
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
            if values.len() < 2 {
                return String::new();
            }
            let min_v = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max_v = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = (max_v - min_v).max(1e-6);
            let w = 640.0;
            let h = 96.0;
            let mut pts = Vec::with_capacity(values.len());
            for (i, &v) in values.iter().enumerate() {
                let x = (i as f64 / (values.len() - 1) as f64) * w;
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
            cards.push_str(&format!("<div class=\"card\"><div class=\"k\">Verdict</div><div class=\"v\">{}</div></div>", esc(q.quality_verdict())));
            sections.push_str(&format!("<section><h2>Video Quality Metrics</h2><div class=\"grid\">{cards}</div></section>"));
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
            sections.push_str(&format!(
                "<section><h2>Stereo Phase Correlation</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Avg Correlation</div><div class=\"v\">{:+.3}</div></div>\
                <div class=\"card\"><div class=\"k\">Min Phase</div><div class=\"v\">{:+.3}</div></div>\
                <div class=\"card\"><div class=\"k\">Out-of-Phase</div><div class=\"v\">{:.1}% ({})</div></div>\
                </div></section>",
                ph.average_phase,
                ph.min_phase,
                ph.out_of_phase_percent,
                ph.out_of_phase_intervals.len()
            ));
        }

        if let Some(ev) = &self.video_events {
            sections.push_str(&format!(
                "<section><h2>Video Events</h2><div class=\"grid\">\
                <div class=\"card\"><div class=\"k\">Black Frames</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Freeze Intervals</div><div class=\"v\">{}</div></div>\
                <div class=\"card\"><div class=\"k\">Scene Cuts</div><div class=\"v\">{}</div></div>\
                </div></section>",
                ev.count_kind(VideoEventKind::BlackFrame),
                ev.count_kind(VideoEventKind::FreezeFrame),
                ev.count_kind(VideoEventKind::SceneCut)
            ));
        }

        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
            <title>Analytics Report — {title}</title>\
            <style>\
            body{{background:#0b0f17;color:#e2e8f0;font-family:system-ui,-apple-system,sans-serif;max-width:920px;margin:2rem auto;padding:0 1.25rem;}}\
            h1{{font-size:1.5rem;margin-bottom:.25rem;}} h2{{font-size:1.05rem;color:#94a3b8;border-bottom:1px solid #1e293b;padding-bottom:.35rem;margin-top:1.75rem;}}\
            .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:.75rem;margin:.75rem 0;}}\
            .card{{background:#111827;border:1px solid #1f2937;border-radius:8px;padding:.75rem;}}\
            .k{{font-size:.75rem;color:#94a3b8;text-transform:uppercase;letter-spacing:.04em;}}\
            .v{{font-size:1.15rem;font-weight:600;margin-top:.2rem;color:#f8fafc;}}\
            .chart{{width:100%;height:96px;background:#0f172a;border:1px solid #1e293b;border-radius:6px;margin-top:.5rem;}}\
            </style></head><body>\
            <h1>Analytics Report — {title}</h1>\
            <p style=\"color:#64748b;font-size:.85rem;\">Generated by Aagedal Media Converter 5.0</p>\
            {sections}</body></html>",
            title = esc(&self.file_name)
        )
    }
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
}
