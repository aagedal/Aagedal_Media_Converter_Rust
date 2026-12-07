use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Still-image screenshot format options (matching Swift `PreviewPlayerController_Screenshot.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScreenshotFormat {
    #[default]
    Png,
    Jpeg,
    JpegXl,
    Avif,
    Tiff,
}

impl ScreenshotFormat {
    pub const ALL: &'static [Self] = &[
        Self::Png,
        Self::Jpeg,
        Self::JpegXl,
        Self::Avif,
        Self::Tiff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::JpegXl => "JPEG XL",
            Self::Avif => "AVIF",
            Self::Tiff => "TIFF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::JpegXl => "jxl",
            Self::Avif => "avif",
            Self::Tiff => "tiff",
        }
    }

    pub fn supports_alpha(self) -> bool {
        matches!(self, Self::Png | Self::JpegXl | Self::Tiff)
    }

    /// FFmpeg encoder arguments for single-frame still capture.
    pub fn ffmpeg_encoder_args(self) -> Vec<String> {
        match self {
            Self::Png => vec!["-c:v".into(), "png".into()],
            Self::Jpeg => vec!["-c:v".into(), "mjpeg".into(), "-q:v".into(), "2".into()],
            Self::JpegXl => vec![
                "-c:v".into(),
                "libjxl".into(),
                "-distance".into(),
                "1.0".into(),
            ],
            Self::Avif => vec![
                "-c:v".into(),
                "libaom-av1".into(),
                "-still-picture".into(),
                "1".into(),
                "-crf".into(),
                "18".into(),
            ],
            Self::Tiff => vec![
                "-c:v".into(),
                "tiff".into(),
                "-compression_algo".into(),
                "deflate".into(),
            ],
        }
    }
}

/// Alpha channel handling preference for preview still-image capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ScreenshotAlphaHandling {
    #[default]
    Auto,
    UseSelectedFormat,
}

impl ScreenshotAlphaHandling {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::UseSelectedFormat];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (PNG for alpha)",
            Self::UseSelectedFormat => "Always Use Selected Format",
        }
    }
}

/// Persisted still-frame screenshot settings by source bit depth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotSettings {
    /// Dedicated folder for still-frame screenshots; `None` saves into the active output folder.
    #[serde(default)]
    pub output_dir: Option<PathBuf>,
    #[serde(default)]
    pub eight_bit_format: ScreenshotFormat,
    #[serde(default = "default_ten_bit_format")]
    pub ten_bit_format: ScreenshotFormat,
    #[serde(default = "default_high_bit_format")]
    pub high_bit_format: ScreenshotFormat,
    #[serde(default)]
    pub alpha_handling: ScreenshotAlphaHandling,
}

fn default_ten_bit_format() -> ScreenshotFormat {
    ScreenshotFormat::Png
}

fn default_high_bit_format() -> ScreenshotFormat {
    ScreenshotFormat::Tiff
}

impl Default for ScreenshotSettings {
    fn default() -> Self {
        Self {
            output_dir: None,
            eight_bit_format: ScreenshotFormat::Png,
            ten_bit_format: ScreenshotFormat::Png,
            high_bit_format: ScreenshotFormat::Tiff,
            alpha_handling: ScreenshotAlphaHandling::Auto,
        }
    }
}

impl ScreenshotSettings {
    /// Resolves the screenshot destination directory, preferring the dedicated `output_dir`
    /// when configured and otherwise falling back to `fallback`.
    pub fn resolve_output_dir(&self, fallback: &Path) -> PathBuf {
        self.output_dir
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
            .unwrap_or_else(|| fallback.to_path_buf())
    }
    pub fn resolve_format(&self, bit_depth: u8, has_alpha: bool) -> ScreenshotFormat {
        let selected = if bit_depth > 10 {
            self.high_bit_format
        } else if bit_depth == 10 {
            self.ten_bit_format
        } else {
            self.eight_bit_format
        };
        if has_alpha
            && self.alpha_handling == ScreenshotAlphaHandling::Auto
            && !selected.supports_alpha()
        {
            ScreenshotFormat::Png
        } else {
            selected
        }
    }
}

/// Builds a non-colliding frame screenshot path like `<output_dir>/<stem>_still_00-01-23-450.<ext>`.
pub fn generate_frame_screenshot_path(
    output_dir: &Path,
    source_path: &Path,
    timestamp_secs: f64,
    format: ScreenshotFormat,
) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("frame");
    let ts = timestamp_secs.max(0.0);
    let total_ms = (ts * 1000.0).round() as u64;
    let h = total_ms / 3_600_000;
    let m = (total_ms / 60_000) % 60;
    let s = (total_ms / 1_000) % 60;
    let ms = total_ms % 1_000;
    let ext = format.extension();

    let base = output_dir.join(format!("{stem}_still_{h:02}-{m:02}-{s:02}-{ms:03}.{ext}"));
    if !base.exists() {
        return base;
    }
    for n in 2..=999 {
        let cand =
            output_dir.join(format!("{stem}_still_{h:02}-{m:02}-{s:02}-{ms:03}_{n}.{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    base
}

// ============================================================================
// Playhead-Synchronized Stereo Audio Level Meter (dBFS)
// ============================================================================

pub const METER_FLOOR_DB: f32 = -60.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioMeterSample {
    pub timestamp_secs: f64,
    pub left_rms_db: f32,
    pub right_rms_db: f32,
    pub left_peak_db: f32,
    pub right_peak_db: f32,
}

impl Default for AudioMeterSample {
    fn default() -> Self {
        Self {
            timestamp_secs: 0.0,
            left_rms_db: METER_FLOOR_DB,
            right_rms_db: METER_FLOOR_DB,
            left_peak_db: METER_FLOOR_DB,
            right_peak_db: METER_FLOOR_DB,
        }
    }
}

/// Pre-computed per-bucket stereo L/R RMS & Peak dBFS envelope for real-time preview VU meters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioMeterTrack {
    pub bucket_ms: u32,
    pub samples: Vec<AudioMeterSample>,
}

impl AudioMeterTrack {
    /// Decodes raw interleaved stereo 16-bit signed little-endian PCM into `bucket_ms` dBFS buckets.
    pub fn from_stereo_s16le_pcm(pcm: &[u8], sample_rate: u32, bucket_ms: u32) -> Self {
        let bucket_ms = bucket_ms.clamp(20, 500);
        let frames_per_bucket =
            ((u64::from(sample_rate.max(8000)) * u64::from(bucket_ms)) / 1000).max(1) as usize;
        let bytes_per_frame = 4usize; // 2 channels * i16
        let bytes_per_bucket = frames_per_bucket * bytes_per_frame;
        let mut samples = Vec::with_capacity(pcm.len() / bytes_per_bucket.max(1) + 1);

        for (idx, chunk) in pcm.chunks(bytes_per_bucket).enumerate() {
            let mut l_sq = 0.0f64;
            let mut r_sq = 0.0f64;
            let mut l_peak = 0.0f64;
            let mut r_peak = 0.0f64;
            let mut count = 0usize;

            for frame in chunk.as_chunks::<4>().0 {
                let l = f64::from(i16::from_le_bytes([frame[0], frame[1]])) / 32768.0;
                let r = f64::from(i16::from_le_bytes([frame[2], frame[3]])) / 32768.0;
                let la = l.abs();
                let ra = r.abs();
                l_sq += l * l;
                r_sq += r * r;
                if la > l_peak {
                    l_peak = la;
                }
                if ra > r_peak {
                    r_peak = ra;
                }
                count += 1;
            }
            if count == 0 {
                continue;
            }
            let l_rms = (l_sq / count as f64).sqrt();
            let r_rms = (r_sq / count as f64).sqrt();
            samples.push(AudioMeterSample {
                timestamp_secs: (idx as f64) * (f64::from(bucket_ms) / 1000.0),
                left_rms_db: amp_to_db(l_rms),
                right_rms_db: amp_to_db(r_rms),
                left_peak_db: amp_to_db(l_peak),
                right_peak_db: amp_to_db(r_peak),
            });
        }

        Self { bucket_ms, samples }
    }

    /// Looks up the audio level bucket at `timestamp_secs` in O(1).
    pub fn sample_at(&self, timestamp_secs: f64) -> Option<AudioMeterSample> {
        if self.samples.is_empty() || !timestamp_secs.is_finite() || timestamp_secs < 0.0 {
            return None;
        }
        let idx = ((timestamp_secs * 1000.0) / f64::from(self.bucket_ms.max(1))).floor() as usize;
        self.samples.get(idx).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

fn amp_to_db(amp: f64) -> f32 {
    if amp <= 1e-6 {
        METER_FLOOR_DB
    } else {
        (20.0 * amp.log10() as f32).clamp(METER_FLOOR_DB, 0.0)
    }
}

/// Maps a dBFS value in `[-60.0, 0.0]` into a normalized `[0.0, 1.0]` meter bar fraction.
pub fn db_to_meter_fraction(db: f32) -> f32 {
    ((db - METER_FLOOR_DB) / (0.0 - METER_FLOOR_DB)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_screenshot_format_for_bit_depth_and_alpha() {
        let settings = ScreenshotSettings {
            output_dir: None,
            eight_bit_format: ScreenshotFormat::Jpeg,
            ten_bit_format: ScreenshotFormat::Avif,
            high_bit_format: ScreenshotFormat::Tiff,
            alpha_handling: ScreenshotAlphaHandling::Auto,
        };
        assert_eq!(settings.resolve_format(8, false), ScreenshotFormat::Jpeg);
        assert_eq!(settings.resolve_format(8, true), ScreenshotFormat::Png);
        assert_eq!(settings.resolve_format(10, false), ScreenshotFormat::Avif);
        assert_eq!(settings.resolve_format(10, true), ScreenshotFormat::Png);
        assert_eq!(settings.resolve_format(12, true), ScreenshotFormat::Tiff);
    }

    #[test]
    fn computes_stereo_dbfs_audio_meter_buckets() {
        // 1 second of 8kHz stereo PCM: left = full-scale square (+/-16384 = -6dBFS), right = silence
        let mut pcm = Vec::with_capacity(8000 * 4);
        for i in 0..8000 {
            let l: i16 = if i % 2 == 0 { 16384 } else { -16384 };
            let r: i16 = 0;
            pcm.extend_from_slice(&l.to_le_bytes());
            pcm.extend_from_slice(&r.to_le_bytes());
        }
        let track = AudioMeterTrack::from_stereo_s16le_pcm(&pcm, 8000, 50);
        assert_eq!(track.samples.len(), 20);
        let s = track.sample_at(0.52).unwrap();
        assert!((s.left_rms_db - (-6.02)).abs() < 0.2);
        assert!((s.left_peak_db - (-6.02)).abs() < 0.2);
        assert_eq!(s.right_rms_db, METER_FLOOR_DB);
        assert!(db_to_meter_fraction(s.left_rms_db) > 0.85);
        assert_eq!(db_to_meter_fraction(METER_FLOOR_DB), 0.0);
    }
}
