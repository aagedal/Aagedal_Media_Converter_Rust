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
// Playhead-Synchronized Multi-Channel Audio Level Meter (dBFS, 1–8 channels)
// ============================================================================

pub const METER_FLOOR_DB: f32 = -60.0;
pub const MAX_METER_CHANNELS: usize = 8;

fn default_meter_channels() -> u8 {
    2
}

fn default_channel_levels() -> [f32; MAX_METER_CHANNELS] {
    [METER_FLOOR_DB; MAX_METER_CHANNELS]
}

/// Returns concise standard channel labels matching `channels` (`1..=8`).
pub fn meter_channel_labels(channels: u8) -> &'static [&'static str] {
    match channels {
        0 | 1 => &["M"],
        2 => &["L", "R"],
        3 => &["L", "R", "C"],
        4 => &["1", "2", "3", "4"],
        5 => &["L", "R", "C", "Ls", "Rs"],
        6 => &["L", "R", "C", "LFE", "Ls", "Rs"],
        7 => &["1", "2", "3", "4", "5", "6", "7"],
        _ => &["1", "2", "3", "4", "5", "6", "7", "8"],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioMeterSample {
    pub timestamp_secs: f64,
    pub left_rms_db: f32,
    pub right_rms_db: f32,
    pub left_peak_db: f32,
    pub right_peak_db: f32,
    #[serde(default = "default_meter_channels")]
    pub channels: u8,
    #[serde(default = "default_channel_levels")]
    pub channel_rms_db: [f32; MAX_METER_CHANNELS],
    #[serde(default = "default_channel_levels")]
    pub channel_peak_db: [f32; MAX_METER_CHANNELS],
}

impl AudioMeterSample {
    pub fn channel_count(&self) -> usize {
        (self.channels as usize).clamp(1, MAX_METER_CHANNELS)
    }

    pub fn rms_db(&self, ch: usize) -> f32 {
        if ch < MAX_METER_CHANNELS {
            self.channel_rms_db[ch]
        } else {
            METER_FLOOR_DB
        }
    }

    pub fn peak_db(&self, ch: usize) -> f32 {
        if ch < MAX_METER_CHANNELS {
            self.channel_peak_db[ch]
        } else {
            METER_FLOOR_DB
        }
    }
}

impl Default for AudioMeterSample {
    fn default() -> Self {
        Self {
            timestamp_secs: 0.0,
            left_rms_db: METER_FLOOR_DB,
            right_rms_db: METER_FLOOR_DB,
            left_peak_db: METER_FLOOR_DB,
            right_peak_db: METER_FLOOR_DB,
            channels: 2,
            channel_rms_db: [METER_FLOOR_DB; MAX_METER_CHANNELS],
            channel_peak_db: [METER_FLOOR_DB; MAX_METER_CHANNELS],
        }
    }
}

/// Pre-computed per-bucket multi-channel (1–8 ch) RMS & Peak dBFS envelope for real-time preview VU meters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioMeterTrack {
    pub bucket_ms: u32,
    #[serde(default = "default_meter_channels")]
    pub channels: u8,
    pub samples: Vec<AudioMeterSample>,
}

impl AudioMeterTrack {
    /// Decodes raw interleaved stereo 16-bit signed little-endian PCM into `bucket_ms` dBFS buckets.
    pub fn from_stereo_s16le_pcm(pcm: &[u8], sample_rate: u32, bucket_ms: u32) -> Self {
        Self::from_multichannel_s16le_pcm(pcm, 2, sample_rate, bucket_ms)
    }

    /// Decodes raw interleaved N-channel (`1..=8`) 16-bit signed little-endian PCM into `bucket_ms` dBFS buckets.
    pub fn from_multichannel_s16le_pcm(
        pcm: &[u8],
        channels: u32,
        sample_rate: u32,
        bucket_ms: u32,
    ) -> Self {
        let mut cursor = std::io::Cursor::new(pcm);
        Self::from_multichannel_s16le_reader(&mut cursor, channels, sample_rate, bucket_ms)
            .unwrap_or_default()
    }

    /// Streams raw interleaved N-channel (`1..=8`) 16-bit signed little-endian PCM from `reader`
    /// one bucket at a time into `bucket_ms` dBFS buckets (O(bucket) scratch RAM instead of buffering
    /// hours of raw PCM in memory).
    pub fn from_multichannel_s16le_reader<R: std::io::Read>(
        reader: &mut R,
        channels: u32,
        sample_rate: u32,
        bucket_ms: u32,
    ) -> std::io::Result<Self> {
        let ch_count = (channels as usize).clamp(1, MAX_METER_CHANNELS);
        let bucket_ms = bucket_ms.clamp(20, 500);
        let frames_per_bucket =
            ((u64::from(sample_rate.max(8000)) * u64::from(bucket_ms)) / 1000).max(1) as usize;
        let bytes_per_frame = ch_count * 2;
        let bytes_per_bucket = frames_per_bucket * bytes_per_frame;
        let mut samples = Vec::new();
        let mut bucket_buf = vec![0u8; bytes_per_bucket];
        let mut idx = 0usize;

        loop {
            let mut filled = 0usize;
            while filled < bytes_per_bucket {
                match reader.read(&mut bucket_buf[filled..bytes_per_bucket]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            if filled < bytes_per_frame {
                break;
            }
            let chunk = &bucket_buf[..filled];
            let mut sq = [0.0f64; MAX_METER_CHANNELS];
            let mut peak = [0.0f64; MAX_METER_CHANNELS];
            let mut count = 0usize;

            for frame in chunk.chunks_exact(bytes_per_frame) {
                for ch in 0..ch_count {
                    let off = ch * 2;
                    let v = f64::from(i16::from_le_bytes([frame[off], frame[off + 1]])) / 32768.0;
                    let a = v.abs();
                    sq[ch] += v * v;
                    if a > peak[ch] {
                        peak[ch] = a;
                    }
                }
                count += 1;
            }
            if count > 0 {
                let mut channel_rms_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
                let mut channel_peak_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
                for ch in 0..ch_count {
                    let rms = (sq[ch] / count as f64).sqrt();
                    channel_rms_db[ch] = amp_to_db(rms);
                    channel_peak_db[ch] = amp_to_db(peak[ch]);
                }
                let r_idx = if ch_count >= 2 { 1 } else { 0 };
                samples.push(AudioMeterSample {
                    timestamp_secs: (idx as f64) * (f64::from(bucket_ms) / 1000.0),
                    left_rms_db: channel_rms_db[0],
                    right_rms_db: channel_rms_db[r_idx],
                    left_peak_db: channel_peak_db[0],
                    right_peak_db: channel_peak_db[r_idx],
                    channels: ch_count as u8,
                    channel_rms_db,
                    channel_peak_db,
                });
                idx += 1;
            }
            if filled < bytes_per_bucket {
                break;
            }
        }

        Ok(Self {
            bucket_ms,
            channels: ch_count as u8,
            samples,
        })
    }

    pub fn channel_count(&self) -> usize {
        (self.channels as usize).clamp(1, MAX_METER_CHANNELS)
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

    #[test]
    fn computes_mono_and_six_channel_dbfs_audio_meter_buckets() {
        // Mono 1ch: -6dBFS square wave
        let mut mono_pcm = Vec::with_capacity(8000 * 2);
        for i in 0..8000 {
            let v: i16 = if i % 2 == 0 { 16384 } else { -16384 };
            mono_pcm.extend_from_slice(&v.to_le_bytes());
        }
        let mono = AudioMeterTrack::from_multichannel_s16le_pcm(&mono_pcm, 1, 8000, 50);
        assert_eq!(mono.channel_count(), 1);
        let ms = mono.sample_at(0.1).unwrap();
        assert_eq!(ms.channel_count(), 1);
        assert!((ms.rms_db(0) - (-6.02)).abs() < 0.2);
        assert_eq!(meter_channel_labels(1), &["M"]);

        // 5.1 (6ch): channel 2 (Center) has signal, all others silent
        let mut surround_pcm = Vec::with_capacity(8000 * 6 * 2);
        for i in 0..8000 {
            let c: i16 = if i % 2 == 0 { 16384 } else { -16384 };
            for ch in 0..6 {
                let sample = if ch == 2 { c } else { 0 };
                surround_pcm.extend_from_slice(&sample.to_le_bytes());
            }
        }
        let surround = AudioMeterTrack::from_multichannel_s16le_pcm(&surround_pcm, 6, 8000, 50);
        assert_eq!(surround.channel_count(), 6);
        let ss = surround.sample_at(0.25).unwrap();
        assert_eq!(ss.channel_count(), 6);
        assert_eq!(ss.rms_db(0), METER_FLOOR_DB);
        assert_eq!(ss.rms_db(1), METER_FLOOR_DB);
        assert!((ss.rms_db(2) - (-6.02)).abs() < 0.2);
        assert_eq!(ss.rms_db(5), METER_FLOOR_DB);
        assert_eq!(meter_channel_labels(6), &["L", "R", "C", "LFE", "Ls", "Rs"]);
    }
}
