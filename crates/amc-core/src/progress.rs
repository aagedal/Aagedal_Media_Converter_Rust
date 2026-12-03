use crate::metadata::format_duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FfmpegProgress {
    pub out_time_secs: f64,
    pub speed: Option<f64>,
    pub fps: Option<f64>,
    pub bitrate: Option<String>,
    pub frame: Option<u64>,
    pub fraction: f64,
    pub eta_seconds: Option<f64>,
    pub finished: bool,
}

impl FfmpegProgress {
    pub fn eta_label(&self) -> Option<String> {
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

/// Incremental line-by-line parser for FFmpeg `-progress pipe:1` output.
#[derive(Debug, Clone, Default)]
pub struct FfmpegProgressParser {
    total_duration: Option<f64>,
    current: FfmpegProgress,
}

impl FfmpegProgressParser {
    pub fn new(total_duration: Option<f64>) -> Self {
        Self {
            total_duration: total_duration.filter(|d| d.is_finite() && *d > 0.0),
            current: FfmpegProgress::default(),
        }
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
                    && us >= 0 {
                        self.current.out_time_secs = us as f64 / 1_000_000.0;
                    }
            }
            "fps" => {
                if let Ok(fps) = val.parse::<f64>()
                    && fps.is_finite() && fps > 0.0 {
                        self.current.fps = Some(fps);
                    }
            }
            "speed" => {
                let clean = val.trim_end_matches('x').trim();
                if let Ok(speed) = clean.parse::<f64>()
                    && speed.is_finite() && speed > 0.0 {
                        self.current.speed = Some(speed);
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
                if let Some(total) = self.total_duration {
                    self.current.fraction = if self.current.finished {
                        1.0
                    } else {
                        (self.current.out_time_secs / total).clamp(0.0, 0.999)
                    };
                    if let Some(speed) = self.current.speed {
                        let remaining = (total - self.current.out_time_secs).max(0.0);
                        self.current.eta_seconds = if self.current.finished {
                            Some(0.0)
                        } else {
                            Some(remaining / speed)
                        };
                    }
                }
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
}
