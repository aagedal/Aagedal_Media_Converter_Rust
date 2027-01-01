//! Peak and RMS envelopes for drawing audio waveforms as vectors (Swift `WaveformEnvelope`,
//! `StreamingWaveformEnvelope`, `WaveformEnvelopeCache` and `WaveformEnvelopeView`).
//!
//! The envelope keeps amplitude precision independently of display size: each coarser level
//! combines adjacent bins, so short transients survive at any zoom. A parallel set of levels
//! holds each bin's mean square, so views can draw an RMS core inside the peak outline.

use std::time::{Duration, Instant};

/// The smallest and largest sample in one bin, clamped to full scale.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EnvelopePeak {
    pub min: f32,
    pub max: f32,
}

impl EnvelopePeak {
    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

/// A peak and mean-square pyramid for one audio channel.
#[derive(Debug, Clone, PartialEq)]
pub struct WaveformEnvelope {
    levels: Vec<Vec<EnvelopePeak>>,
    /// Mean square per bin, parallel to `levels`; empty when unknown.
    power_levels: Vec<Vec<f32>>,
    duration: f64,
    frames_per_bin: usize,
    frame_count: usize,
    sample_rate: f64,
}

impl WaveformEnvelope {
    /// Builds the pyramid from base bins. A `mean_squares` array of the wrong length is
    /// dropped rather than misaligned.
    pub fn from_bins(
        peaks: Vec<EnvelopePeak>,
        mean_squares: Vec<f32>,
        frame_count: usize,
        frames_per_bin: usize,
        sample_rate: f64,
    ) -> Self {
        let sample_rate = sample_rate.max(1.0);
        let has_power = !peaks.is_empty() && mean_squares.len() == peaks.len();
        let mut levels = vec![peaks];
        while let Some(previous) = levels.last().filter(|level| level.len() > 1) {
            let next = previous
                .chunks(2)
                .map(|pair| pair.iter().copied().fold(pair[0], EnvelopePeak::union))
                .collect();
            levels.push(next);
        }
        let mut power_levels = if has_power {
            vec![mean_squares]
        } else {
            Vec::new()
        };
        while let Some(previous) = power_levels.last().filter(|level| level.len() > 1) {
            let next = previous
                .chunks(2)
                .map(|pair| (pair[0] + pair[pair.len() - 1]) / 2.0)
                .collect();
            power_levels.push(next);
        }
        Self {
            levels,
            power_levels,
            duration: frame_count as f64 / sample_rate,
            frames_per_bin: frames_per_bin.max(1),
            frame_count,
            sample_rate,
        }
    }

    /// Seconds of audio the envelope covers.
    pub fn duration(&self) -> f64 {
        self.duration
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn has_power(&self) -> bool {
        !self.power_levels.is_empty()
    }

    /// The pyramid level whose bins are no wider than one display pixel.
    pub fn level(&self, seconds_per_pixel: f64) -> usize {
        if self.duration <= 0.0 || self.frame_count == 0 || seconds_per_pixel <= 0.0 {
            return 0;
        }
        let ratio = (seconds_per_pixel / self.seconds_per_bin(0)).max(1.0);
        (ratio.log2().floor().max(0.0) as usize).min(self.levels.len().saturating_sub(1))
    }

    pub fn seconds_per_bin(&self, level: usize) -> f64 {
        self.frames_per_bin as f64 * 2f64.powi(level as i32) / self.sample_rate
    }

    /// The extremes over a time range; silence outside the decoded audio.
    pub fn peak(&self, start: f64, end: f64, level: usize) -> EnvelopePeak {
        let Some((index, range)) = self.bin_range(start, end, level) else {
            return EnvelopePeak::default();
        };
        self.levels[index][range]
            .iter()
            .copied()
            .fold(EnvelopePeak::default(), EnvelopePeak::union)
    }

    /// Root mean square over a time range, or `None` when the envelope has no power data.
    pub fn rms(&self, start: f64, end: f64, level: usize) -> Option<f32> {
        if self.power_levels.is_empty() {
            return None;
        }
        let Some((index, range)) = self.bin_range(start, end, level) else {
            return Some(0.0);
        };
        let power = &self.power_levels[index][range];
        Some((power.iter().sum::<f32>() / power.len() as f32).sqrt())
    }

    /// Peak and RMS interpolated between neighbouring base bins, so a pixel narrower than one
    /// bin follows a smooth outline instead of a step.
    pub fn interpolated(&self, time: f64) -> (EnvelopePeak, Option<f32>) {
        let silent_rms = (!self.power_levels.is_empty()).then_some(0.0);
        let Some(base) = self.levels.first().filter(|base| !base.is_empty()) else {
            return (EnvelopePeak::default(), silent_rms);
        };
        if self.duration <= 0.0 || time < 0.0 || time >= self.duration {
            return (EnvelopePeak::default(), silent_rms);
        }
        let last = base.len() - 1;
        let position = (time / self.seconds_per_bin(0) - 0.5).clamp(0.0, last as f64);
        let lower = position as usize;
        let upper = (lower + 1).min(last);
        let fraction = (position - lower as f64) as f32;
        let mix = |a: f32, b: f32| a + (b - a) * fraction;
        let peak = EnvelopePeak {
            min: mix(base[lower].min, base[upper].min),
            max: mix(base[lower].max, base[upper].max),
        };
        let rms = self
            .power_levels
            .first()
            .map(|power| mix(power[lower], power[upper]).max(0.0).sqrt());
        (peak, rms)
    }

    fn bin_range(
        &self,
        start: f64,
        end: f64,
        level: usize,
    ) -> Option<(usize, std::ops::Range<usize>)> {
        if self.duration <= 0.0 || self.frame_count == 0 || start >= self.duration || end <= 0.0 {
            return None;
        }
        let index = level.min(self.levels.len().checked_sub(1)?);
        let count = self.levels[index].len();
        if count == 0 {
            return None;
        }
        let seconds = self.seconds_per_bin(index);
        let lower = ((start / seconds).floor().max(0.0) as usize).min(count - 1);
        let upper = ((end / seconds).ceil().max(0.0) as usize)
            .max(lower + 1)
            .min(count);
        Some((index, lower..upper))
    }

    /// Combines channels decoded together into one envelope. Peaks take the extremes, so
    /// opposite-phase channels don't cancel; power is averaged.
    pub fn merging(channels: &[WaveformEnvelope]) -> Option<WaveformEnvelope> {
        let first = channels.first()?;
        let base_len = first.levels.first()?.len();
        let compatible = channels.iter().all(|channel| {
            channel.frame_count == first.frame_count
                && channel.frames_per_bin == first.frames_per_bin
                && channel.sample_rate == first.sample_rate
                && channel.levels.first().map(Vec::len) == Some(base_len)
        });
        if !compatible {
            return None;
        }
        if channels.len() == 1 {
            return Some(first.clone());
        }
        let mut peaks = first.levels[0].clone();
        for channel in &channels[1..] {
            for (merged, peak) in peaks.iter_mut().zip(&channel.levels[0]) {
                *merged = merged.union(*peak);
            }
        }
        let mut mean_squares = Vec::new();
        if channels
            .iter()
            .all(|channel| channel.power_levels.first().map(Vec::len) == Some(base_len))
        {
            mean_squares = vec![0.0; base_len];
            for channel in channels {
                for (sum, power) in mean_squares.iter_mut().zip(&channel.power_levels[0]) {
                    *sum += power;
                }
            }
            let scale = 1.0 / channels.len() as f32;
            mean_squares.iter_mut().for_each(|value| *value *= scale);
        }
        Some(Self::from_bins(
            peaks,
            mean_squares,
            first.frame_count,
            first.frames_per_bin,
            first.sample_rate,
        ))
    }

    const CACHE_MAGIC: u64 = 0x324B_4145_5043_4D41; // "AMCPEAK2", little endian
    const CACHE_HEADER: usize = 40;
    const CACHE_BYTES_PER_BIN: usize = 12;
    const CACHE_MAX_BINS: usize = 2_000_000;

    /// Base peaks and power in Swift's `WaveformEnvelopeCache` layout; coarser levels are
    /// rebuilt on load. `None` without power data.
    pub fn to_cache_bytes(&self) -> Option<Vec<u8>> {
        let peaks = self.levels.first()?;
        let power = self
            .power_levels
            .first()
            .filter(|power| power.len() == peaks.len())?;
        if peaks.is_empty() {
            return None;
        }
        let mut data =
            Vec::with_capacity(Self::CACHE_HEADER + peaks.len() * Self::CACHE_BYTES_PER_BIN);
        data.extend_from_slice(&Self::CACHE_MAGIC.to_le_bytes());
        data.extend_from_slice(&(self.frame_count as u64).to_le_bytes());
        data.extend_from_slice(&(self.frames_per_bin as u64).to_le_bytes());
        data.extend_from_slice(&self.duration.to_bits().to_le_bytes());
        data.extend_from_slice(&(peaks.len() as u64).to_le_bytes());
        for (peak, mean_square) in peaks.iter().zip(power) {
            data.extend_from_slice(&peak.min.to_le_bytes());
            data.extend_from_slice(&peak.max.to_le_bytes());
            data.extend_from_slice(&mean_square.to_le_bytes());
        }
        Some(data)
    }

    /// Reads a cache written by [`Self::to_cache_bytes`] (or by the Swift app), rejecting
    /// truncated, oversized or out-of-range data.
    pub fn from_cache_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < Self::CACHE_HEADER
            || data.len() > Self::CACHE_HEADER + Self::CACHE_MAX_BINS * Self::CACHE_BYTES_PER_BIN
        {
            return None;
        }
        let integer =
            |offset: usize| u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap());
        let float =
            |offset: usize| f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
        let frames = integer(8);
        let bin_size = integer(16);
        let duration = f64::from_bits(integer(24));
        let count = integer(32);
        if integer(0) != Self::CACHE_MAGIC
            || frames == 0
            || bin_size == 0
            || !duration.is_finite()
            || duration <= 0.0
            || count == 0
            || count > Self::CACHE_MAX_BINS as u64
            || count != (frames - 1) / bin_size + 1
            || data.len() != Self::CACHE_HEADER + count as usize * Self::CACHE_BYTES_PER_BIN
        {
            return None;
        }
        let mut peaks = Vec::with_capacity(count as usize);
        let mut mean_squares = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            let offset = Self::CACHE_HEADER + index * Self::CACHE_BYTES_PER_BIN;
            let (min, max, mean_square) = (float(offset), float(offset + 4), float(offset + 8));
            let valid = (-1.0..=0.0).contains(&min)
                && (0.0..=1.0).contains(&max)
                && (0.0..=1.0).contains(&mean_square);
            if !valid {
                return None;
            }
            peaks.push(EnvelopePeak { min, max });
            mean_squares.push(mean_square);
        }
        let rate = frames as f64 / duration;
        if !rate.is_finite() || rate <= 0.0 {
            return None;
        }
        Some(Self::from_bins(
            peaks,
            mean_squares,
            frames as usize,
            bin_size as usize,
            rate,
        ))
    }
}

/// Consumes arbitrarily split interleaved `f32le` PCM without retaining the recording,
/// keeping one envelope per channel. Rebinning bounds memory when the source's duration
/// metadata underestimates its length.
#[derive(Debug)]
pub struct StreamingWaveformEnvelope {
    channels: usize,
    sample_rate: f64,
    max_bins: usize,
    frames_per_bin: usize,
    frame_count: usize,
    pending: Vec<u8>,
    peaks: Vec<Vec<EnvelopePeak>>,
    sums_of_squares: Vec<Vec<f64>>,
    last_snapshot: Instant,
    snapshot_interval: Duration,
}

impl StreamingWaveformEnvelope {
    pub const DEFAULT_MAX_BINS: usize = 2_000_000;
    const MIN_FRAMES_PER_BIN: usize = 256;
    const MIN_SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);

    /// `max_bins` is shared across channels.
    pub fn new(channels: usize, sample_rate: f64, duration: f64, max_bins: usize) -> Self {
        let channels = channels.max(1);
        let max_bins = (max_bins / channels).max(1);
        let expected = if duration.is_finite() {
            duration.max(0.0) * sample_rate
        } else {
            0.0
        };
        let frames_per_bin = Self::MIN_FRAMES_PER_BIN
            .max((expected.min((usize::MAX / 2) as f64) / max_bins as f64).ceil() as usize);
        Self {
            channels,
            sample_rate: sample_rate.max(1.0),
            max_bins,
            frames_per_bin,
            frame_count: 0,
            pending: Vec::new(),
            peaks: vec![Vec::new(); channels],
            sums_of_squares: vec![Vec::new(); channels],
            last_snapshot: Instant::now(),
            snapshot_interval: Self::MIN_SNAPSHOT_INTERVAL,
        }
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn append(&mut self, data: &[u8]) {
        let bytes_per_frame = self.channels * 4;
        let owned;
        let bytes: &[u8] = if self.pending.is_empty() {
            data
        } else {
            self.pending.extend_from_slice(data);
            owned = std::mem::take(&mut self.pending);
            &owned
        };
        let complete = bytes.len() / bytes_per_frame * bytes_per_frame;
        let mut offset = 0;
        while offset < complete {
            if self.frame_count / self.frames_per_bin >= self.max_bins {
                self.halve_resolution();
            }
            let bin = self.frame_count / self.frames_per_bin;
            if bin == self.peaks[0].len() {
                for channel in 0..self.channels {
                    self.peaks[channel].push(EnvelopePeak::default());
                    self.sums_of_squares[channel].push(0.0);
                }
            }
            // Update each bin once per chunk rather than once per frame.
            let frames = (self.frames_per_bin - self.frame_count % self.frames_per_bin)
                .min((complete - offset) / bytes_per_frame);
            for channel in 0..self.channels {
                let mut peak = self.peaks[channel][bin];
                let mut sum = 0.0f64;
                let mut position = offset + channel * 4;
                for _ in 0..frames {
                    let value =
                        f32::from_le_bytes(bytes[position..position + 4].try_into().unwrap());
                    if value.is_finite() {
                        let clamped = value.clamp(-1.0, 1.0);
                        peak.min = peak.min.min(clamped);
                        peak.max = peak.max.max(clamped);
                        sum += f64::from(clamped * clamped);
                    }
                    position += bytes_per_frame;
                }
                self.peaks[channel][bin] = peak;
                self.sums_of_squares[channel][bin] += sum;
            }
            offset += frames * bytes_per_frame;
            self.frame_count += frames;
        }
        self.pending = bytes[complete..].to_vec();
    }

    /// One envelope per decoded channel.
    pub fn channel_envelopes(&self) -> Vec<WaveformEnvelope> {
        (0..self.channels)
            .map(|channel| {
                let mean_squares = self.sums_of_squares[channel]
                    .iter()
                    .enumerate()
                    .map(|(bin, sum)| {
                        let frames = self
                            .frames_per_bin
                            .min(self.frame_count.saturating_sub(bin * self.frames_per_bin))
                            .max(1);
                        (sum / frames as f64).min(1.0) as f32
                    })
                    .collect();
                WaveformEnvelope::from_bins(
                    self.peaks[channel].clone(),
                    mean_squares,
                    self.frame_count,
                    self.frames_per_bin,
                    self.sample_rate,
                )
            })
            .collect()
    }

    /// The envelopes decoded so far, at most every interval, for drawing a waveform while it
    /// decodes. The interval grows with the snapshot's own cost, so long recordings don't
    /// spend their decode time copying envelopes.
    pub fn snapshot_if_due(&mut self) -> Option<Vec<WaveformEnvelope>> {
        let start = Instant::now();
        if self.frame_count == 0
            || start.duration_since(self.last_snapshot) < self.snapshot_interval
        {
            return None;
        }
        let envelopes = self.channel_envelopes();
        let finished = Instant::now();
        self.last_snapshot = finished;
        self.snapshot_interval = Self::MIN_SNAPSHOT_INTERVAL.max((finished - start) * 4);
        Some(envelopes)
    }

    fn halve_resolution(&mut self) {
        for channel in 0..self.channels {
            self.peaks[channel] = self.peaks[channel]
                .chunks(2)
                .map(|pair| pair.iter().copied().fold(pair[0], EnvelopePeak::union))
                .collect();
            self.sums_of_squares[channel] = self.sums_of_squares[channel]
                .chunks(2)
                .map(|pair| pair.iter().sum())
                .collect();
        }
        self.frames_per_bin *= 2;
    }
}

/// How sample amplitude maps to waveform height (Swift `WaveformAmplitudeScale`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WaveformAmplitudeScale {
    #[default]
    Linear,
    Logarithmic,
}

impl WaveformAmplitudeScale {
    pub const LOG_FLOOR_DB: f64 = -60.0;

    pub fn from_log(log_scale: bool) -> Self {
        if log_scale {
            Self::Logarithmic
        } else {
            Self::Linear
        }
    }

    /// Fraction of the half-height for an amplitude after gain, from 0 to 1.
    pub fn height(self, amplitude: f64, gain: f64) -> f64 {
        let level = amplitude.abs() * gain;
        if !level.is_finite() || level <= 0.0 {
            return 0.0;
        }
        match self {
            Self::Linear => level.min(1.0),
            Self::Logarithmic => (1.0 - 20.0 * level.log10() / Self::LOG_FLOOR_DB).clamp(0.0, 1.0),
        }
    }
}

/// One display column of a waveform lane, in lane-local coordinates (y grows downward).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvelopeColumn {
    /// Left edge of the column.
    pub x: f32,
    pub peak_top: f32,
    pub peak_bottom: f32,
    /// The RMS core, inside the peak band; `None` without power data.
    pub rms: Option<(f32, f32)>,
    /// Peaks reach full scale after gain.
    pub clipped: bool,
}

/// How to lay one envelope out in a lane (Swift `WaveformEnvelopeView`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvelopeLayout {
    pub width: f32,
    pub height: f32,
    /// Width of one device pixel in layout units (`1 / scale factor`).
    pub pixel: f32,
    /// Source time at the lane's left edge, e.g. a clip's trim start.
    pub source_start: f64,
    /// Seconds the lane's width spans; audio past the decoded part draws as a hairline.
    pub duration: f64,
    /// Display gain; below 1 shows an export volume cut.
    pub gain: f64,
    pub scale: WaveformAmplitudeScale,
}

impl EnvelopeLayout {
    /// Half the lane less a 2-unit margin, as Swift leaves room for the clip caps.
    pub fn half_height(&self) -> f32 {
        (self.height / 2.0 - 2.0).max(0.0)
    }

    /// Height of the yellow caps marking clipped columns.
    pub fn clip_cap(&self) -> f32 {
        (self.pixel * 2.0).max(2.0)
    }
}

/// Samples the envelope once per device pixel: peaks at coarse zoom, interpolated bins where a
/// pixel is narrower than one bin. Silence still draws at least a hairline.
pub fn envelope_columns(
    envelope: &WaveformEnvelope,
    layout: &EnvelopeLayout,
) -> Vec<EnvelopeColumn> {
    if layout.width <= 0.0 || layout.height <= 0.0 {
        return Vec::new();
    }
    let pixel = f64::from(layout.pixel.clamp(0.125, 1.0));
    let width = f64::from(layout.width);
    let duration = layout.duration.max(0.001);
    let seconds_per_point = duration / width;
    let seconds_per_pixel = seconds_per_point * pixel;
    let level = envelope.level(seconds_per_pixel);
    let interpolate = seconds_per_pixel < envelope.seconds_per_bin(0);
    let gain = if layout.gain.is_finite() {
        layout.gain.clamp(0.01, 16.0)
    } else {
        4.0
    };
    let mid = f64::from(layout.height) / 2.0;
    let half = f64::from(layout.half_height());
    let columns = (width / pixel).ceil() as usize;
    let mut out = Vec::with_capacity(columns);
    for column in 0..columns {
        let x = column as f64 * pixel;
        let time = layout.source_start + x * seconds_per_point;
        let (peak, rms) = if interpolate {
            envelope.interpolated(time + seconds_per_pixel / 2.0)
        } else {
            (
                envelope.peak(time, time + seconds_per_pixel, level),
                envelope.rms(time, time + seconds_per_pixel, level),
            )
        };
        let top =
            (mid - pixel / 2.0).min(mid - layout.scale.height(f64::from(peak.max), gain) * half);
        let bottom =
            (mid + pixel / 2.0).max(mid + layout.scale.height(f64::from(peak.min), gain) * half);
        let rms = rms.map(|rms| {
            let extent = layout.scale.height(f64::from(rms), gain) * half;
            (
                (mid - extent).max(top) as f32,
                (mid + extent).min(bottom) as f32,
            )
        });
        out.push(EnvelopeColumn {
            x: x as f32,
            peak_top: top as f32,
            peak_bottom: bottom as f32,
            rms,
            clipped: f64::from(peak.max.max(-peak.min)) * gain >= 1.0,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(frames: &[[f32; 2]]) -> Vec<u8> {
        frames
            .iter()
            .flat_map(|frame| frame.iter().flat_map(|sample| sample.to_le_bytes()))
            .collect()
    }

    #[test]
    fn streaming_builder_keeps_channels_apart_across_split_chunks() {
        // 600 frames: left a full-scale square wave, right silent.
        let frames: Vec<[f32; 2]> = (0..600)
            .map(|i| [if i % 2 == 0 { 1.0 } else { -1.0 }, 0.0])
            .collect();
        let bytes = pcm(&frames);
        let mut builder = StreamingWaveformEnvelope::new(2, 48_000.0, 0.0, 2_000_000);
        // Split mid-sample so frames straddle chunks.
        for chunk in bytes.chunks(37) {
            builder.append(chunk);
        }
        assert_eq!(builder.frame_count(), 600);
        let envelopes = builder.channel_envelopes();
        assert_eq!(envelopes.len(), 2);
        let left = envelopes[0].peak(0.0, 1.0, 0);
        assert_eq!((left.min, left.max), (-1.0, 1.0));
        assert!((envelopes[0].rms(0.0, 1.0, 0).unwrap() - 1.0).abs() < 1e-6);
        assert_eq!(envelopes[1].peak(0.0, 1.0, 0), EnvelopePeak::default());
        assert_eq!(envelopes[1].rms(0.0, 1.0, 0), Some(0.0));
        // 600 frames in 256-frame bins.
        assert_eq!(envelopes[0].levels[0].len(), 3);
        assert!((envelopes[0].duration() - 600.0 / 48_000.0).abs() < 1e-12);
    }

    #[test]
    fn streaming_builder_halves_resolution_past_its_bin_budget() {
        let frames: Vec<[f32; 2]> = (0..4096).map(|i| [(i as f32 / 4096.0), 0.0]).collect();
        // Budget of 4 bins per channel.
        let mut builder = StreamingWaveformEnvelope::new(2, 48_000.0, 0.0, 8);
        builder.append(&pcm(&frames));
        let envelope = &builder.channel_envelopes()[0];
        assert!(envelope.levels[0].len() <= 4);
        assert_eq!(envelope.frame_count(), 4096);
        let peak = envelope.peak(0.0, 1.0, 0);
        assert!((peak.max - 4095.0 / 4096.0).abs() < 1e-6);
    }

    #[test]
    fn pyramid_keeps_transients_at_coarse_levels() {
        let mut peaks = vec![
            EnvelopePeak {
                min: -0.1,
                max: 0.1
            };
            64
        ];
        peaks[37] = EnvelopePeak {
            min: -0.9,
            max: 0.8,
        };
        let envelope = WaveformEnvelope::from_bins(peaks, vec![0.01; 64], 64 * 256, 256, 48_000.0);
        assert_eq!(envelope.levels.len(), 7);
        let top = envelope.levels.last().unwrap()[0];
        assert_eq!((top.min, top.max), (-0.9, 0.8));
        // A whole-clip pixel picks a coarse level and still sees the transient.
        let level = envelope.level(envelope.duration());
        assert!(level >= 5);
        assert_eq!(envelope.peak(0.0, envelope.duration(), level).max, 0.8);
        assert!((envelope.rms(0.0, envelope.duration(), level).unwrap() - 0.1).abs() < 1e-6);
    }

    #[test]
    fn merging_takes_extremes_and_averages_power() {
        let a = WaveformEnvelope::from_bins(
            vec![EnvelopePeak {
                min: -0.5,
                max: 0.2,
            }],
            vec![0.04],
            100,
            256,
            48_000.0,
        );
        let b = WaveformEnvelope::from_bins(
            vec![EnvelopePeak {
                min: -0.1,
                max: 0.7,
            }],
            vec![0.16],
            100,
            256,
            48_000.0,
        );
        let merged = WaveformEnvelope::merging(&[a, b]).unwrap();
        assert_eq!(
            merged.levels[0][0],
            EnvelopePeak {
                min: -0.5,
                max: 0.7
            }
        );
        assert!((merged.power_levels[0][0] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn cache_round_trips_and_rejects_corruption() {
        let frames: Vec<[f32; 2]> = (0..2000)
            .map(|i| [((i as f32) * 0.01).sin() * 0.5, 0.0])
            .collect();
        let mut builder = StreamingWaveformEnvelope::new(2, 48_000.0, 0.0, 2_000_000);
        builder.append(&pcm(&frames));
        let envelope = builder.channel_envelopes().remove(0);
        let bytes = envelope.to_cache_bytes().unwrap();
        assert_eq!(&bytes[..8], b"AMCPEAK2");
        let restored = WaveformEnvelope::from_cache_bytes(&bytes).unwrap();
        assert_eq!(restored.levels, envelope.levels);
        assert_eq!(restored.power_levels, envelope.power_levels);
        assert_eq!(restored.frame_count(), 2000);
        assert!((restored.sample_rate - 48_000.0).abs() < 1e-6);
        assert!(WaveformEnvelope::from_cache_bytes(&bytes[..bytes.len() - 1]).is_none());
        // A first-bin maximum beyond full scale.
        let first_max = WaveformEnvelope::CACHE_HEADER + 4;
        let mut bad = bytes.clone();
        bad[first_max..first_max + 4].copy_from_slice(&2.0f32.to_le_bytes());
        assert!(WaveformEnvelope::from_cache_bytes(&bad).is_none());
    }

    #[test]
    fn amplitude_scale_matches_swift() {
        let lin = WaveformAmplitudeScale::Linear;
        let log = WaveformAmplitudeScale::Logarithmic;
        assert_eq!(lin.height(0.25, 2.0), 0.5);
        assert_eq!(lin.height(0.8, 2.0), 1.0);
        assert_eq!(lin.height(0.0, 2.0), 0.0);
        // -20 dBFS sits two thirds up a -60 dB floor.
        assert!((log.height(0.1, 1.0) - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(log.height(0.0001, 1.0), 0.0);
        assert_eq!(log.height(1.0, 1.0), 1.0);
    }

    #[test]
    fn columns_draw_rms_inside_peaks_and_hairlines_past_the_decoded_part() {
        // Half a second decoded of a one-second lane.
        let bins = 24_000 / 256 + 1;
        let envelope = WaveformEnvelope::from_bins(
            vec![
                EnvelopePeak {
                    min: -0.5,
                    max: 0.5
                };
                bins
            ],
            vec![0.0625; bins],
            24_000,
            256,
            48_000.0,
        );
        let layout = EnvelopeLayout {
            width: 100.0,
            height: 44.0,
            pixel: 0.5,
            source_start: 0.0,
            duration: 1.0,
            gain: 1.0,
            scale: WaveformAmplitudeScale::Linear,
        };
        let columns = envelope_columns(&envelope, &layout);
        assert_eq!(columns.len(), 200);
        let first = columns[0];
        // Half-height 20 around a mid line at 22.
        assert!((first.peak_top - 12.0).abs() < 1e-4);
        assert!((first.peak_bottom - 32.0).abs() < 1e-4);
        let (rms_top, rms_bottom) = first.rms.unwrap();
        assert!((rms_top - 17.0).abs() < 1e-4 && (rms_bottom - 27.0).abs() < 1e-4);
        assert!(!first.clipped);
        let undecoded = columns[150];
        assert!((undecoded.peak_bottom - undecoded.peak_top - 0.5).abs() < 1e-4);
        // Doubling the gain reaches full scale and marks clipping.
        let loud = envelope_columns(
            &envelope,
            &EnvelopeLayout {
                gain: 2.0,
                ..layout
            },
        );
        assert!(loud[0].clipped);
        assert!((loud[0].peak_top - 2.0).abs() < 1e-4);
        // Starting the lane 0.45 s in leaves only 0.05 s of decoded audio at its left.
        let trimmed = envelope_columns(
            &envelope,
            &EnvelopeLayout {
                source_start: 0.45,
                ..layout
            },
        );
        assert!((trimmed[0].peak_top - 12.0).abs() < 1e-4);
        assert!((trimmed[20].peak_bottom - trimmed[20].peak_top - 0.5).abs() < 1e-4);
    }
}
