use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

/// Number of logarithmic frequency bands in the live preview spectrum analyzer.
pub const SPECTRUM_BANDS: usize = 24;

/// How frequency ranges map to visualizer bands (Swift `FrequencyDistribution`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrequencyDistribution {
    /// Logarithmic (base-2) spacing: perceptual, good for music.
    Logarithmic,
    /// Mel scale: psychoacoustic model with a smoother bass-to-treble transition.
    #[default]
    Mel,
    /// Linear: equal Hz per band, a technical metering look.
    Linear,
}

impl FrequencyDistribution {
    pub const ALL: [Self; 3] = [Self::Logarithmic, Self::Mel, Self::Linear];

    pub fn label(self) -> &'static str {
        match self {
            Self::Logarithmic => "Logarithmic",
            Self::Mel => "Mel Scale",
            Self::Linear => "Linear",
        }
    }

    /// `band_count + 1` band edges in Hz from `min_hz` to `max_hz`.
    pub fn band_edges(self, min_hz: f64, max_hz: f64, band_count: usize) -> Vec<f64> {
        let n = band_count.max(1) as f64;
        let hz_to_mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
        let mel_to_hz = |mel: f64| 700.0 * (10f64.powf(mel / 2595.0) - 1.0);
        (0..=band_count.max(1))
            .map(|i| {
                let t = i as f64 / n;
                match self {
                    Self::Logarithmic => {
                        (min_hz.ln() + (max_hz.ln() - min_hz.ln()) * t).exp()
                    }
                    Self::Mel => {
                        let (lo, hi) = (hz_to_mel(min_hz), hz_to_mel(max_hz));
                        mel_to_hz(lo + (hi - lo) * t)
                    }
                    Self::Linear => min_hz + (max_hz - min_hz) * t,
                }
            })
            .collect()
    }
}

/// A timestamped logarithmic audio frequency spectrum snapshot (`0.0..=1.0` per band).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSpectrumFrame {
    pub time_secs: f64,
    pub bands: Vec<f32>,
}

/// Pre-extracted audio spectrum timeline for O(log N) live preview visualization
/// (ported from Swift `AudioFrequencyAnalyzer.swift`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioSpectrumTrack {
    pub band_count: usize,
    pub frames: Vec<AudioSpectrumFrame>,
}

impl AudioSpectrumTrack {
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Returns the spectrum band magnitudes at `time_secs` via binary search.
    pub fn bands_at(&self, time_secs: f64) -> Option<&[f32]> {
        if self.frames.is_empty() {
            return None;
        }
        let idx = self
            .frames
            .partition_point(|f| f.time_secs <= time_secs)
            .saturating_sub(1);
        self.frames.get(idx).map(|f| f.bands.as_slice())
    }
}

/// Pure-Rust real-time radix-2 FFT frequency band analyzer (40 Hz – 16 kHz bands, spaced by a
/// [`FrequencyDistribution`])
/// with Hann windowing, instant attack / smooth decay, and rolling peak normalization.
pub struct AudioFrequencyAnalyzer {
    fft_size: usize,
    band_count: usize,
    window: Vec<f32>,
    band_bin_ranges: Vec<(usize, usize)>,
    bands: Vec<f32>,
    rolling_peaks: Vec<f32>,
    smooth_decay: f32,
    peak_decay: f32,
}

impl AudioFrequencyAnalyzer {
    /// Creates a new FFT analyzer with logarithmic bands (`fft_size` must be a power of two,
    /// e.g. `2048` or `4096`).
    pub fn new(band_count: usize, fft_size: usize, sample_rate: f64) -> Self {
        Self::with_distribution(
            band_count,
            fft_size,
            sample_rate,
            FrequencyDistribution::Logarithmic,
        )
    }

    /// Creates a new FFT analyzer whose bands follow `distribution`.
    pub fn with_distribution(
        band_count: usize,
        fft_size: usize,
        sample_rate: f64,
        distribution: FrequencyDistribution,
    ) -> Self {
        let fft_size = fft_size.next_power_of_two().clamp(256, 8192);
        let band_count = band_count.clamp(4, 64);
        let half_n = fft_size / 2;

        // Hann window
        let window: Vec<f32> = (0..fft_size)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / (fft_size - 1) as f32).cos()))
            .collect();

        // Frequency bands from 40 Hz to min(16 kHz, Nyquist * 0.9)
        let min_freq = 40.0f64;
        let max_freq = (sample_rate * 0.45).clamp(2000.0, 16_000.0);
        let bin_hz = sample_rate / fft_size as f64;
        let edges = distribution.band_edges(min_freq, max_freq, band_count);

        let mut band_bin_ranges = Vec::with_capacity(band_count);
        for b in 0..band_count {
            let (f0, f1) = (edges[b], edges[b + 1]);
            let lo = ((f0 / bin_hz).floor() as usize).clamp(1, half_n - 1);
            let hi = ((f1 / bin_hz).ceil() as usize).clamp(lo + 1, half_n);
            band_bin_ranges.push((lo, hi));
        }

        Self {
            fft_size,
            band_count,
            window,
            band_bin_ranges,
            bands: vec![0.0; band_count],
            rolling_peaks: vec![1e-3; band_count],
            smooth_decay: 0.78,
            peak_decay: 0.996,
        }
    }

    pub fn fft_size(&self) -> usize {
        self.fft_size
    }

    pub fn bands(&self) -> &[f32] {
        &self.bands
    }

    /// Processes a window of mono `f32` PCM samples and updates the smoothed normalized bands (`0.0..=1.0`).
    pub fn process_frame(&mut self, samples: &[f32]) -> &[f32] {
        let n = self.fft_size;
        let mut real = vec![0.0f32; n];
        let mut imag = vec![0.0f32; n];
        let copy_len = samples.len().min(n);
        for i in 0..copy_len {
            real[i] = samples[i] * self.window[i];
        }

        fft_radix2(&mut real, &mut imag);

        let inv_n = 1.0 / (n as f32);
        for (idx, &(lo, hi)) in self.band_bin_ranges.iter().enumerate() {
            let mut sum = 0.0f32;
            let count = (hi - lo).max(1) as f32;
            for k in lo..hi {
                let mag = (real[k] * real[k] + imag[k] * imag[k]).sqrt() * inv_n;
                sum += mag;
            }
            let avg = sum / count;
            // Convert magnitude to dB-like perceptual compression (0..1)
            let db = 20.0 * (avg.max(1e-6)).log10();
            let perceptual = ((db + 64.0) / 58.0).clamp(0.0, 1.0);

            self.rolling_peaks[idx] = (self.rolling_peaks[idx] * self.peak_decay)
                .max(perceptual)
                .max(0.25);
            let normalized = (perceptual / self.rolling_peaks[idx]).clamp(0.0, 1.0);

            if normalized >= self.bands[idx] {
                self.bands[idx] = normalized;
            } else {
                self.bands[idx] = (self.bands[idx] * self.smooth_decay).max(normalized);
            }
        }

        &self.bands
    }

    /// Analyzes a full mono `f32` PCM buffer into an `AudioSpectrumTrack` at `frames_per_sec`.
    pub fn analyze_pcm(
        samples: &[f32],
        sample_rate: u32,
        band_count: usize,
        frames_per_sec: f64,
    ) -> AudioSpectrumTrack {
        Self::analyze_pcm_with_distribution(
            samples,
            sample_rate,
            band_count,
            frames_per_sec,
            FrequencyDistribution::Logarithmic,
        )
    }

    /// [`Self::analyze_pcm`] with bands spaced by `distribution`.
    pub fn analyze_pcm_with_distribution(
        samples: &[f32],
        sample_rate: u32,
        band_count: usize,
        frames_per_sec: f64,
        distribution: FrequencyDistribution,
    ) -> AudioSpectrumTrack {
        let sr = sample_rate.max(8000) as f64;
        let fps = frames_per_sec.clamp(4.0, 30.0);
        let fft_size = 2048usize;
        let hop = ((sr / fps).round() as usize).max(256);
        let mut analyzer = Self::with_distribution(band_count, fft_size, sr, distribution);
        let mut frames = Vec::new();
        let mut pos = 0usize;
        while pos < samples.len() {
            let end = (pos + fft_size).min(samples.len());
            let bands = analyzer.process_frame(&samples[pos..end]).to_vec();
            frames.push(AudioSpectrumFrame {
                time_secs: pos as f64 / sr,
                bands,
            });
            pos += hop;
        }
        AudioSpectrumTrack {
            band_count: analyzer.band_count,
            frames,
        }
    }
}

/// In-place iterative radix-2 Cooley-Tukey FFT (`real.len()` must be a power of 2).
fn fft_radix2(real: &mut [f32], imag: &mut [f32]) {
    let n = real.len();
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            real.swap(i, j);
            imag.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let angle = -2.0 * PI / (len as f32);
        let w_len_r = angle.cos();
        let w_len_i = angle.sin();
        let mut start = 0usize;
        while start < n {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..half {
                let u = start + k;
                let v = u + half;
                let tr = real[v] * wr - imag[v] * wi;
                let ti = real[v] * wi + imag[v] * wr;
                real[v] = real[u] - tr;
                imag[v] = imag[u] - ti;
                real[u] += tr;
                imag[u] += ti;
                let next_wr = wr * w_len_r - wi * w_len_i;
                wi = wr * w_len_i + wi * w_len_r;
                wr = next_wr;
            }
            start += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_detects_sine_wave_in_expected_frequency_band() {
        let sr = 48_000u32;
        // Generate 0.25s of 1 kHz sine wave
        let samples: Vec<f32> = (0..12_000)
            .map(|i| (2.0 * PI * 1000.0 * i as f32 / sr as f32).sin() * 0.8)
            .collect();
        let track = AudioFrequencyAnalyzer::analyze_pcm(&samples, sr, SPECTRUM_BANDS, 15.0);
        assert!(!track.is_empty());
        let bands = track.bands_at(0.1).unwrap();
        assert_eq!(bands.len(), SPECTRUM_BANDS);

        // 1 kHz lies in the middle of the 40 Hz..16 kHz log scale (~index 11..14)
        let peak_band = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap();
        assert!(
            (10..=15).contains(&peak_band),
            "expected 1 kHz peak near mid-band (10..=15), got band {peak_band}: {bands:?}"
        );
        assert!(bands[peak_band] > 0.7);
    }

    #[test]
    fn band_edges_follow_each_distribution() {
        for dist in FrequencyDistribution::ALL {
            let edges = dist.band_edges(40.0, 16_000.0, 8);
            assert_eq!(edges.len(), 9);
            assert!((edges[0] - 40.0).abs() < 1e-6, "{dist:?}");
            assert!((edges[8] - 16_000.0).abs() < 1e-6, "{dist:?}");
            assert!(edges.windows(2).all(|w| w[1] > w[0]), "{dist:?}");
        }
        let mid = |d: FrequencyDistribution| d.band_edges(40.0, 16_000.0, 2)[1];
        // Log puts the middle edge lowest, linear highest, mel in between.
        assert!(mid(FrequencyDistribution::Logarithmic) < mid(FrequencyDistribution::Mel));
        assert!(mid(FrequencyDistribution::Mel) < mid(FrequencyDistribution::Linear));
        assert!((mid(FrequencyDistribution::Linear) - 8_020.0).abs() < 1e-6);
    }

    #[test]
    fn linear_distribution_moves_a_1khz_tone_into_a_low_band() {
        let sr = 48_000u32;
        let samples: Vec<f32> = (0..12_000)
            .map(|i| (2.0 * PI * 1000.0 * i as f32 / sr as f32).sin() * 0.8)
            .collect();
        let track = AudioFrequencyAnalyzer::analyze_pcm_with_distribution(
            &samples,
            sr,
            SPECTRUM_BANDS,
            15.0,
            FrequencyDistribution::Linear,
        );
        let bands = track.bands_at(0.1).unwrap();
        let peak_band = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap();
        // 1 kHz of a 40 Hz..16 kHz linear split in 24 bands (~665 Hz each) lands in band 1.
        assert_eq!(peak_band, 1, "{bands:?}");
    }

    #[test]
    fn frequency_distribution_serializes_like_swift() {
        assert_eq!(
            serde_json::to_string(&FrequencyDistribution::Mel).unwrap(),
            "\"mel\""
        );
        assert_eq!(FrequencyDistribution::default(), FrequencyDistribution::Mel);
    }
}
