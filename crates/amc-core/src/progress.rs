use crate::metadata::format_duration;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FfmpegProgress {
    pub out_time_secs: f64,
    pub speed: Option<f64>,
    pub fps: Option<f64>,
    pub bitrate: Option<String>,
    pub frame: Option<u64>,
    pub fraction: f64,
    pub eta_seconds: Option<f64>,
    pub status_message: Option<String>,
    pub finished: bool,
}

impl FfmpegProgress {
    pub fn eta_label(&self) -> Option<String> {
        if let Some(msg) = &self.status_message {
            return Some(msg.clone());
        }
        let eta = self.eta_seconds?;
        if !eta.is_finite() || eta < 0.0 {
            return None;
        }
        Some(format!("ETA {}", format_duration(eta)))
    }

    pub fn speed_label(&self) -> Option<String> {
        let s = self.speed?;
        if !s.is_finite() || s <= 0.0 {
            return None;
        }
        Some(format!("{s:.2}x"))
    }
}

/// Detects when FFmpeg stops advancing frames for >= `threshold` (default 5s),
/// typically while flushing/closing a large MP4/MOV/MXF container.
/// Ported from Swift `FrameStallTracker` (`FFMPEGProgressParser.swift`).
#[derive(Debug, Clone)]
pub struct FrameStallTracker {
    last_frame: Option<u64>,
    last_change: Instant,
    stall_threshold: Duration,
    stalled: bool,
}

impl Default for FrameStallTracker {
    fn default() -> Self {
        Self::new(Duration::from_secs(5))
    }
}

impl FrameStallTracker {
    pub fn new(stall_threshold: Duration) -> Self {
        Self {
            last_frame: None,
            last_change: Instant::now(),
            stall_threshold,
            stalled: false,
        }
    }

    pub fn update(&mut self, frame: u64) -> Option<&'static str> {
        self.update_at(frame, Instant::now())
    }

    pub fn update_at(&mut self, frame: u64, now: Instant) -> Option<&'static str> {
        if self.last_frame != Some(frame) {
            self.last_frame = Some(frame);
            self.last_change = now;
            self.stalled = false;
            return None;
        }
        if now.saturating_duration_since(self.last_change) >= self.stall_threshold {
            self.stalled = true;
            return Some("Closing file...");
        }
        if self.stalled {
            Some("Closing file...")
        } else {
            None
        }
    }

    pub fn reset(&mut self) {
        self.last_frame = None;
        self.last_change = Instant::now();
        self.stalled = false;
    }
}

/// Parses an FFmpeg `HH:MM:SS.ffffff` timestamp string into seconds.
pub fn parse_ffmpeg_out_time(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("N/A") || trimmed.starts_with('-') {
        return None;
    }
    let mut parts = trimmed.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let total = h * 3600.0 + m * 60.0 + s;
    (total.is_finite() && total >= 0.0).then_some(total)
}

/// Incremental line-by-line parser for FFmpeg `-progress pipe:1` output.
/// Enforces monotonic progress within a pass, ignores high-fps/negative timestamp
/// spikes, falls back cleanly to `out_time=` or frame-count progress (stream copy),
/// and tracks frame stalls ("Closing file...").
#[derive(Debug, Clone)]
pub struct FfmpegProgressParser {
    total_duration: Option<f64>,
    frame_rate: Option<f64>,
    current: FfmpegProgress,
    block_has_time: bool,
    observed_time_progress: bool,
    max_fraction: f64,
    last_valid_speed: Option<f64>,
    stall_tracker: FrameStallTracker,
}

impl Default for FfmpegProgressParser {
    fn default() -> Self {
        Self::new(None)
    }
}

impl FfmpegProgressParser {
    pub fn new(total_duration: Option<f64>) -> Self {
        Self {
            total_duration: total_duration.filter(|d| d.is_finite() && *d > 0.0),
            frame_rate: None,
            current: FfmpegProgress::default(),
            block_has_time: false,
            observed_time_progress: false,
            max_fraction: 0.0,
            last_valid_speed: None,
            stall_tracker: FrameStallTracker::default(),
        }
    }

    /// Supplies source video frame rate for frame-count progress fallback when FFmpeg
    /// emits `out_time_us=N/A` (e.g., stream copy or raw elementary streams).
    pub fn with_frame_rate(mut self, fps: Option<f64>) -> Self {
        self.frame_rate = fps.filter(|f| f.is_finite() && *f > 0.1 && *f <= 1000.0);
        self
    }

    /// Feed a single line from FFmpeg's progress stdout.
    /// Returns `Some(FfmpegProgress)` whenever a complete progress block (`progress=continue|end`) arrives.
    pub fn push_line(&mut self, line: &str) -> Option<FfmpegProgress> {
        let line = line.trim();
        let (key, val) = line.split_once('=')?;
        let val = val.trim();

        match key {
            "out_time_us" | "out_time_ms" => {
                // FFmpeg reports microseconds in both out_time_us and (historically) out_time_ms.
                if let Ok(us) = val.parse::<i64>()
                    && us >= 0
                {
                    let secs = us as f64 / 1_000_000.0;
                    if secs.is_finite() {
                        // Guard against bogus huge DTS spikes (> 10x total duration + 60s).
                        let within_bounds = self
                            .total_duration
                            .is_none_or(|total| secs <= total * 10.0 + 60.0);
                        if within_bounds {
                            self.current.out_time_secs = secs;
                            self.block_has_time = true;
                            if us > 0 {
                                self.observed_time_progress = true;
                            }
                        }
                    }
                }
            }
            "out_time" => {
                if !self.block_has_time
                    && let Some(secs) = parse_ffmpeg_out_time(val)
                {
                    let within_bounds = self
                        .total_duration
                        .is_none_or(|total| secs <= total * 10.0 + 60.0);
                    if within_bounds {
                        self.current.out_time_secs = secs;
                        self.block_has_time = true;
                        if secs > 0.0 {
                            self.observed_time_progress = true;
                        }
                    }
                }
            }
            "fps" => {
                if let Ok(fps) = val.parse::<f64>()
                    && fps.is_finite()
                    && fps > 0.0
                {
                    self.current.fps = Some(fps);
                }
            }
            "speed" => {
                let clean = val.trim_end_matches('x').trim();
                if let Ok(speed) = clean.parse::<f64>()
                    && speed.is_finite()
                    && speed > 0.0
                {
                    self.current.speed = Some(speed);
                    self.last_valid_speed = Some(speed);
                }
            }
            "bitrate" => {
                if val != "N/A" && !val.is_empty() {
                    self.current.bitrate = Some(val.to_string());
                }
            }
            "frame" => {
                if let Ok(frame) = val.parse::<u64>() {
                    self.current.frame = Some(frame);
                }
            }
            "progress" => {
                self.current.finished = val == "end";

                // Stall detection while FFmpeg flushes container trailers
                if self.current.finished {
                    self.current.status_message = None;
                } else if let Some(frame) = self.current.frame
                    && frame > 0
                {
                    self.current.status_message =
                        self.stall_tracker.update(frame).map(str::to_string);
                }

                if let Some(total) = self.total_duration {
                    let raw_fraction = if self.current.finished {
                        1.0
                    } else if self.block_has_time || self.observed_time_progress {
                        (self.current.out_time_secs / total).clamp(0.0, 0.999)
                    } else if let (Some(frame), Some(fps)) = (self.current.frame, self.frame_rate) {
                        // Frame-count fallback for stream copy / N/A out_time
                        let est_time = frame as f64 / fps;
                        self.current.out_time_secs = est_time.min(total);
                        (est_time / total).clamp(0.0, 0.999)
                    } else {
                        0.0
                    };

                    // Monotonic guard: progress within a single FFmpeg pass never moves backwards.
                    let monotonic = if self.current.finished {
                        1.0
                    } else {
                        raw_fraction.max(self.max_fraction)
                    };
                    self.max_fraction = monotonic;
                    self.current.fraction = monotonic;

                    let effective_speed = self.current.speed.or(self.last_valid_speed);
                    if let Some(speed) = effective_speed {
                        let remaining = (total * (1.0 - monotonic)).max(0.0);
                        self.current.eta_seconds = if self.current.finished {
                            Some(0.0)
                        } else {
                            Some(remaining / speed)
                        };
                    }
                }

                self.block_has_time = false;
                return Some(self.current.clone());
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_progress_block() {
        let mut parser = FfmpegProgressParser::new(Some(20.0));
        assert!(parser.push_line("frame=125").is_none());
        assert!(parser.push_line("fps=50.0").is_none());
        assert!(parser.push_line("out_time_us=5000000").is_none());
        assert!(parser.push_line("speed=2.5x").is_none());
        let snap = parser.push_line("progress=continue").unwrap();

        assert!((snap.out_time_secs - 5.0).abs() < 0.001);
        assert!((snap.fraction - 0.25).abs() < 0.001);
        assert_eq!(snap.eta_label().as_deref(), Some("ETA 00:06"));
        assert_eq!(snap.speed_label().as_deref(), Some("2.50x"));
        assert!(!snap.finished);
    }

    #[test]
    fn enforces_monotonic_progress_and_ignores_high_fps_or_negative_spikes() {
        let mut parser = FfmpegProgressParser::new(Some(10.0)).with_frame_rate(Some(24.0));

        // Block 1: valid 4.0s -> 40%
        parser.push_line("frame=96");
        parser.push_line("out_time_us=4000000");
        parser.push_line("speed=2.0x");
        let p1 = parser.push_line("progress=continue").unwrap();
        assert!((p1.fraction - 0.4).abs() < 1e-6);

        // Block 2: bogus negative / N/A out_time_us + high frame count spike
        parser.push_line("frame=500");
        parser.push_line("out_time_us=-500000");
        parser.push_line("speed=N/A");
        let p2 = parser.push_line("progress=continue").unwrap();
        // Must NOT jump to 99.9% from frame=500 once time-based progress is active,
        // and must NOT drop below 0.4!
        assert!((p2.fraction - 0.4).abs() < 1e-6);
        // Should still compute ETA using last valid speed (2.0x -> 6s / 2 = 3s)
        assert_eq!(p2.eta_label().as_deref(), Some("ETA 00:03"));

        // Block 3: out_time= fallback parses HH:MM:SS.ffffff
        parser.push_line("out_time_us=N/A");
        parser.push_line("out_time=00:00:07.500000");
        let p3 = parser.push_line("progress=continue").unwrap();
        assert!((p3.fraction - 0.75).abs() < 1e-6);
    }

    #[test]
    fn falls_back_to_frame_count_for_stream_copy_when_time_is_na() {
        let mut parser = FfmpegProgressParser::new(Some(10.0)).with_frame_rate(Some(25.0));
        parser.push_line("frame=125");
        parser.push_line("out_time_us=N/A");
        parser.push_line("out_time=N/A");
        let p = parser.push_line("progress=continue").unwrap();
        assert!((p.fraction - 0.5).abs() < 1e-6);
    }

    #[test]
    fn stall_tracker_reports_closing_file_after_threshold() {
        let mut tracker = FrameStallTracker::new(Duration::from_secs(5));
        let t0 = Instant::now();
        assert_eq!(tracker.update_at(100, t0), None);
        assert_eq!(tracker.update_at(100, t0 + Duration::from_secs(3)), None);
        assert_eq!(
            tracker.update_at(100, t0 + Duration::from_secs(5)),
            Some("Closing file...")
        );
        assert_eq!(tracker.update_at(101, t0 + Duration::from_secs(6)), None);
    }
}
