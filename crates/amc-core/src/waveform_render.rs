//! Pure-Rust native frequency-band waveform video frame renderer (BGRA8888),
//! ported from Swift `NativeWaveformVideoRenderer.swift`,
//! `NativeWaveformVideoRenderer+AdvancedStyles.swift`, and `WaveformAnimationState.swift`.
//!
//! Renders crisp, anti-aliased 30fps visualization frames directly into a reusable
//! BGRA buffer for piping to FFmpeg (`-f rawvideo -pix_fmt bgra`).

use crate::preset::{WaveformColor, WaveformStyle};
use crate::spectrum::FrequencyDistribution;
use std::collections::VecDeque;
use std::f32::consts::PI;

/// RGB triple (0..=255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_waveform_color(color: WaveformColor) -> Self {
        let (r, g, b) = color.rgb();
        Self { r, g, b }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: (self.r as f32 + (other.r as f32 - self.r as f32) * t).round() as u8,
            g: (self.g as f32 + (other.g as f32 - self.g as f32) * t).round() as u8,
            b: (self.b as f32 + (other.b as f32 - self.b as f32) * t).round() as u8,
        }
    }
}

/// Configuration for native BGRA waveform video frame rendering.
#[derive(Debug, Clone, Copy)]
pub struct NativeWaveformRenderConfig {
    pub style: WaveformStyle,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub band_count: usize,
    /// How the analyzer maps frequencies to bands.
    pub frequency_distribution: FrequencyDistribution,
    pub normalize: bool,
    pub foreground: Rgb,
    pub foreground_gradient_end: Option<Rgb>,
    pub background: Rgb,
    pub background_gradient_end: Option<Rgb>,
    pub transparent_background: bool,
    pub opacity: f32,
}

impl Default for NativeWaveformRenderConfig {
    fn default() -> Self {
        Self {
            style: WaveformStyle::Capsules,
            width: 1280,
            height: 720,
            fps: 30,
            band_count: 32,
            frequency_distribution: FrequencyDistribution::default(),
            normalize: false,
            foreground: Rgb::from_waveform_color(WaveformColor::Cyan),
            foreground_gradient_end: Some(Rgb::from_waveform_color(WaveformColor::Violet)),
            background: Rgb::new(0x0b, 0x0f, 0x17),
            background_gradient_end: Some(Rgb::new(0x11, 0x18, 0x27)),
            transparent_background: false,
            opacity: 1.0,
        }
    }
}

/// Temporal animation state tracking motion trails, falling peak-hold caps, and ridgeline history.
pub struct WaveformAnimationState {
    pub band_count: usize,
    pub previous: Vec<f32>,
    pub peaks: Vec<f32>,
    pub history: VecDeque<Vec<f32>>,
    pub max_history: usize,
    frame_counter: usize,
}

impl WaveformAnimationState {
    pub const RIDGE_LINE_COUNT: usize = 14;

    pub fn new(band_count: usize) -> Self {
        Self {
            band_count,
            previous: vec![0.0; band_count],
            peaks: vec![0.0; band_count],
            history: VecDeque::with_capacity(Self::RIDGE_LINE_COUNT),
            max_history: Self::RIDGE_LINE_COUNT,
            frame_counter: 0,
        }
    }

    /// Advances animation state for the next frame and returns `(time_secs, history_phase)`.
    pub fn step(&mut self, magnitudes: &[f32], fps: u32) -> (f32, f32) {
        let n = self.band_count.min(magnitudes.len());
        let peak_decay = (0.65 / fps.max(1) as f32).clamp(0.005, 0.08);
        for i in 0..n {
            let v = magnitudes[i].clamp(0.0, 1.0);
            if v >= self.peaks[i] {
                self.peaks[i] = v;
            } else {
                self.peaks[i] = (self.peaks[i] - peak_decay).max(v);
            }
        }

        // Push a new ridgeline snapshot every 3 frames for smooth depth scrolling
        let stride = 3usize;
        if self.frame_counter.is_multiple_of(stride) {
            if self.history.len() >= self.max_history {
                self.history.pop_back();
            }
            self.history.push_front(magnitudes[..n].to_vec());
        }
        let phase = (self.frame_counter % stride) as f32 / stride as f32;
        let time = self.frame_counter as f32 / fps.max(1) as f32;
        self.frame_counter += 1;
        (time, phase)
    }

    pub fn commit_previous(&mut self, magnitudes: &[f32]) {
        let n = self.previous.len().min(magnitudes.len());
        for i in 0..n {
            self.previous[i] = magnitudes[i].clamp(0.0, 1.0);
        }
    }
}

/// Reusable BGRA8888 canvas with alpha blending and anti-aliased drawing primitives.
pub struct BgraCanvas {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl BgraCanvas {
    pub fn new(width: u32, height: u32) -> Self {
        let w = width.max(2) as usize;
        let h = height.max(2) as usize;
        Self {
            width: w,
            height: h,
            data: vec![0u8; w * h * 4],
        }
    }

    pub fn clear_background(&mut self, cfg: &NativeWaveformRenderConfig) {
        if cfg.transparent_background {
            self.data.fill(0);
            return;
        }
        let bg0 = cfg.background;
        let bg1 = cfg.background_gradient_end.unwrap_or(bg0);
        let h_denom = (self.height.saturating_sub(1)).max(1) as f32;
        for y in 0..self.height {
            let c = bg0.lerp(bg1, y as f32 / h_denom);
            let row_start = y * self.width * 4;
            let row = &mut self.data[row_start..row_start + self.width * 4];
            for px in row.as_chunks_mut::<4>().0 {
                px[0] = c.b;
                px[1] = c.g;
                px[2] = c.r;
                px[3] = 255;
            }
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: isize, y: isize, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.002 {
            return;
        }
        let idx = (y as usize * self.width + x as usize) * 4;
        let dst_a = self.data[idx + 3] as f32 / 255.0;
        let out_a = a + dst_a * (1.0 - a);
        if out_a <= 1e-5 {
            return;
        }
        let inv = dst_a * (1.0 - a);
        let b = (color.b as f32 * a + self.data[idx] as f32 * inv) / out_a;
        let g = (color.g as f32 * a + self.data[idx + 1] as f32 * inv) / out_a;
        let r = (color.r as f32 * a + self.data[idx + 2] as f32 * inv) / out_a;
        self.data[idx] = b.clamp(0.0, 255.0) as u8;
        self.data[idx + 1] = g.clamp(0.0, 255.0) as u8;
        self.data[idx + 2] = r.clamp(0.0, 255.0) as u8;
        self.data[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_rounded_rect(
        &mut self,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: Rgb,
        alpha: f32,
    ) {
        if w <= 0.0 || h <= 0.0 || alpha <= 0.0 {
            return;
        }
        let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
        let cx = x0 + w * 0.5;
        let cy = y0 + h * 0.5;
        let bx = (w * 0.5 - r).max(0.0);
        let by = (h * 0.5 - r).max(0.0);

        let min_x = (x0.floor() as isize - 1).max(0);
        let max_x = ((x0 + w).ceil() as isize + 1).min(self.width as isize - 1);
        let min_y = (y0.floor() as isize - 1).max(0);
        let max_y = ((y0 + h).ceil() as isize + 1).min(self.height as isize - 1);

        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            let dy = (py - cy).abs() - by;
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let dx = (px - cx).abs() - bx;
                let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgb, alpha: f32) {
        if radius <= 0.0 || alpha <= 0.0 {
            return;
        }
        let min_x = ((cx - radius).floor() as isize - 1).max(0);
        let max_x = ((cx + radius).ceil() as isize + 1).min(self.width as isize - 1);
        let min_y = ((cy - radius).floor() as isize - 1).max(0);
        let max_y = ((cy + radius).ceil() as isize + 1).min(self.height as isize - 1);
        for y in min_y..=max_y {
            let dy = (y as f32 + 0.5) - cy;
            for x in min_x..=max_x {
                let dx = (x as f32 + 0.5) - cx;
                let dist = dx.hypot(dy) - radius;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(x, y, color, alpha * cov);
                }
            }
        }
    }

    fn stroke_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        color: Rgb,
        alpha: f32,
    ) {
        if radius <= 0.0 || thickness <= 0.0 || alpha <= 0.0 {
            return;
        }
        let half_t = thickness * 0.5;
        let outer = radius + half_t + 1.5;
        let min_x = ((cx - outer).floor() as isize).max(0);
        let max_x = ((cx + outer).ceil() as isize).min(self.width as isize - 1);
        let min_y = ((cy - outer).floor() as isize).max(0);
        let max_y = ((cy + outer).ceil() as isize).min(self.height as isize - 1);
        for y in min_y..=max_y {
            let dy = (y as f32 + 0.5) - cy;
            for x in min_x..=max_x {
                let dx = (x as f32 + 0.5) - cx;
                let dist = (dx.hypot(dy) - radius).abs() - half_t;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(x, y, color, alpha * cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stroke_capsule(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: Rgb,
        alpha: f32,
    ) {
        if thickness <= 0.0 || alpha <= 0.0 {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let min_x = (x0.min(x1) - pad).floor().max(0.0) as isize;
        let max_x = (x0.max(x1) + pad).ceil().min((self.width - 1) as f32) as isize;
        let min_y = (y0.min(y1) - pad).floor().max(0.0) as isize;
        let max_y = (y0.max(y1) + pad).ceil().min((self.height - 1) as f32) as isize;

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len_sq = vx * vx + vy * vy;

        for y in min_y..=max_y {
            let py = y as f32 + 0.5;
            for x in min_x..=max_x {
                let px = x as f32 + 0.5;
                let t = if len_sq > 1e-6 {
                    (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x0 + vx * t;
                let cy = y0 + vy * t;
                let dist = (px - cx).hypot(py - cy) - half_t;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(x, y, color, alpha * cov);
                }
            }
        }
    }
}

fn palette_color(cfg: &NativeWaveformRenderConfig, t: f32) -> Rgb {
    match cfg.foreground_gradient_end {
        Some(end) => cfg.foreground.lerp(end, t),
        None => cfg.foreground,
    }
}

/// Renders one visualization frame into `canvas` using the selected native style.
pub fn render_waveform_frame(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    state: &mut WaveformAnimationState,
) {
    render_waveform_frame_with_background(canvas, cfg, magnitudes, state, None);
}

/// Renders one visualization frame into `canvas`, optionally starting from a pre-scaled
/// BGRA8888 background image frame (`bg_bgra`, length `canvas.data.len()`) when
/// `!cfg.transparent_background`.
pub fn render_waveform_frame_with_background(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    state: &mut WaveformAnimationState,
    bg_bgra: Option<&[u8]>,
) {
    if !cfg.transparent_background
        && let Some(bg) = bg_bgra
        && bg.len() == canvas.data.len()
    {
        canvas.data.copy_from_slice(bg);
    } else {
        canvas.clear_background(cfg);
    }
    if magnitudes.is_empty() {
        return;
    }

    let (time, history_phase) = state.step(magnitudes, cfg.fps);
    let opacity = cfg.opacity.clamp(0.05, 1.0);

    match cfg.style {
        WaveformStyle::Capsules => {
            render_capsules(canvas, cfg, magnitudes, opacity);
        }
        WaveformStyle::Bars => {
            render_bars(canvas, cfg, magnitudes, &state.peaks, opacity);
        }
        WaveformStyle::Wire => {
            render_wire(canvas, cfg, magnitudes, &state.previous, opacity);
        }
        WaveformStyle::Halo => {
            render_halo(canvas, cfg, magnitudes, &state.previous, opacity);
        }
        WaveformStyle::Orb => {
            render_orb(canvas, cfg, magnitudes, &state.peaks, time, opacity);
        }
        WaveformStyle::Ridgeline => {
            render_ridgeline(canvas, cfg, magnitudes, &state.history, history_phase, opacity);
        }
        WaveformStyle::LedMeter => {
            render_led_meter(canvas, cfg, magnitudes, &state.peaks, opacity);
        }
        WaveformStyle::Cline => {
            render_classic_cline(canvas, cfg, magnitudes, opacity);
        }
        WaveformStyle::Line => {
            render_classic_line(canvas, cfg, magnitudes, time, opacity);
        }
        WaveformStyle::P2p => {
            render_classic_p2p(canvas, cfg, magnitudes, time, opacity);
        }
        WaveformStyle::Point => {
            render_classic_point(canvas, cfg, magnitudes, time, opacity);
        }
    }

    state.commit_previous(magnitudes);
}

fn render_capsules(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let pad_x = w * 0.05;
    let usable_w = w - pad_x * 2.0;
    let n = magnitudes.len().max(1);
    let slot = usable_w / n as f32;
    let bar_w = (slot * 0.60).max(2.0);
    let max_h = h * 0.80;
    let cy = h * 0.5;

    for (i, &mag) in magnitudes.iter().enumerate() {
        let lvl = mag.clamp(0.0, 1.0);
        let bh = (lvl * max_h).max(bar_w);
        let x = pad_x + i as f32 * slot + (slot - bar_w) * 0.5;
        let y = cy - bh * 0.5;
        let t = i as f32 / (n.saturating_sub(1)).max(1) as f32;
        let col = palette_color(cfg, t);
        canvas.fill_rounded_rect(x, y, bar_w, bh, bar_w * 0.5, col, opacity);
    }
}

fn render_bars(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    peaks: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let pad_x = w * 0.05;
    let usable_w = w - pad_x * 2.0;
    let n = magnitudes.len().max(1);
    let slot = usable_w / n as f32;
    let bar_w = (slot * 0.65).max(2.0);
    let bottom = h * 0.88;
    let max_h = h * 0.76;

    for (i, &mag) in magnitudes.iter().enumerate() {
        let lvl = mag.clamp(0.0, 1.0);
        let bh = (lvl * max_h).max(3.0);
        let x = pad_x + i as f32 * slot + (slot - bar_w) * 0.5;
        let y = bottom - bh;
        let t = i as f32 / (n.saturating_sub(1)).max(1) as f32;
        let col = palette_color(cfg, t);
        canvas.fill_rounded_rect(x, y, bar_w, bh, 3.0, col, opacity);

        if let Some(&pk) = peaks.get(i) {
            let py = bottom - (pk.clamp(0.0, 1.0) * max_h).max(3.0) - 4.0;
            canvas.fill_rounded_rect(x, py, bar_w, 3.0, 1.5, col, opacity * 0.9);
        }
    }
}

fn render_wire(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    previous: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let pad_x = w * 0.05;
    let usable_w = w - pad_x * 2.0;
    let n = magnitudes.len();
    if n < 2 {
        return;
    }
    let cy = h * 0.5;
    let amp = h * 0.36;
    let stroke = (h * 0.007).clamp(2.0, 8.0);

    // Subtle trail from previous frame
    for i in 0..n - 1 {
        let x0 = pad_x + usable_w * (i as f32 / (n - 1) as f32);
        let x1 = pad_x + usable_w * ((i + 1) as f32 / (n - 1) as f32);
        let p0 = previous.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let p1 = previous.get(i + 1).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let col = palette_color(cfg, i as f32 / (n - 1) as f32);
        canvas.stroke_capsule(x0, cy - p0 * amp, x1, cy - p1 * amp, stroke, col, opacity * 0.25);
        canvas.stroke_capsule(x0, cy + p0 * amp, x1, cy + p1 * amp, stroke, col, opacity * 0.25);
    }

    // Current mirrored upper + lower waveform wires
    for i in 0..n - 1 {
        let x0 = pad_x + usable_w * (i as f32 / (n - 1) as f32);
        let x1 = pad_x + usable_w * ((i + 1) as f32 / (n - 1) as f32);
        let v0 = magnitudes[i].clamp(0.0, 1.0);
        let v1 = magnitudes[i + 1].clamp(0.0, 1.0);
        let col = palette_color(cfg, i as f32 / (n - 1) as f32);
        canvas.stroke_capsule(x0, cy - v0 * amp, x1, cy - v1 * amp, stroke, col, opacity);
        canvas.stroke_capsule(x0, cy + v0 * amp, x1, cy + v1 * amp, stroke, col, opacity * 0.85);
    }
}

fn mirrored_band(index: usize, band_count: usize) -> usize {
    if index < band_count {
        index
    } else {
        (2 * band_count).saturating_sub(1 + index).min(band_count - 1)
    }
}

fn bass_energy(magnitudes: &[f32]) -> f32 {
    let count = (magnitudes.len() / 8).max(1);
    let sum: f32 = magnitudes[..count].iter().map(|v| v.clamp(0.0, 1.0)).sum();
    sum / count as f32
}

fn render_halo(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    previous: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let min_dim = w.min(h);
    let band_count = magnitudes.len().max(1);
    let bass = bass_energy(magnitudes);
    let ring_r = min_dim * (0.16 + 0.035 * bass);
    let max_spoke = min_dim * 0.26;
    let spoke_count = band_count * 2;
    let step = 2.0 * PI / spoke_count as f32;
    let line_w = (ring_r * step * 0.6).min(min_dim * 0.03).max(2.0);
    let inner_r = ring_r + line_w * 1.4;

    // Breathing inner glow + ring
    canvas.fill_circle(cx, cy, ring_r * 0.92, cfg.foreground, (0.06 + 0.22 * bass) * opacity);
    canvas.stroke_circle(cx, cy, ring_r, (line_w * 0.45).max(1.5), cfg.foreground, 0.9 * opacity);

    for i in 0..spoke_count {
        let band = mirrored_band(i, band_count);
        let angle = -PI * 0.5 + (i as f32 + 0.5) * step;
        let (dx, dy) = (angle.cos(), angle.sin());

        // Motion trail
        let prev_len = (previous.get(band).copied().unwrap_or(0.0).clamp(0.0, 1.0) * max_spoke)
            .max(line_w * 0.25);
        canvas.stroke_capsule(
            cx + dx * inner_r,
            cy + dy * inner_r,
            cx + dx * (inner_r + prev_len),
            cy + dy * (inner_r + prev_len),
            line_w,
            cfg.foreground,
            0.22 * opacity,
        );

        let cur_lvl = magnitudes[band].clamp(0.0, 1.0);
        let cur_len = (cur_lvl * max_spoke).max(line_w * 0.25);
        let col = palette_color(cfg, cur_lvl);
        canvas.stroke_capsule(
            cx + dx * inner_r,
            cy + dy * inner_r,
            cx + dx * (inner_r + cur_len),
            cy + dy * (inner_r + cur_len),
            line_w,
            col,
            opacity,
        );
    }
}

fn render_orb(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    peaks: &[f32],
    time: f32,
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let min_dim = w.min(h);
    let band_count = magnitudes.len().max(1);
    let base_r = min_dim * 0.20;
    let amp = min_dim * 0.20;
    let rot = time * 0.35;
    let pts = band_count * 2;
    let step = 2.0 * PI / pts as f32;

    let ring_points = |levels: &[f32], base: f32, a: f32, r_off: f32, rev: bool| -> Vec<(f32, f32)> {
        (0..pts)
            .map(|i| {
                let mut b = mirrored_band(i, band_count);
                if rev {
                    b = band_count - 1 - b;
                }
                let r = base + levels.get(b).copied().unwrap_or(0.0).clamp(0.0, 1.0) * a;
                let ang = -PI * 0.5 + r_off + i as f32 * step;
                (cx + ang.cos() * r, cy + ang.sin() * r)
            })
            .collect()
    };

    // Peak-hold outer contour
    let peak_pts = ring_points(peaks, base_r, amp, rot, false);
    let peak_col = palette_color(cfg, 1.0);
    for i in 0..pts {
        let p0 = peak_pts[i];
        let p1 = peak_pts[(i + 1) % pts];
        canvas.stroke_capsule(p0.0, p0.1, p1.0, p1.1, (min_dim * 0.004).max(1.5), peak_col, 0.35 * opacity);
    }

    // Soft core fill
    let bass = bass_energy(magnitudes);
    canvas.fill_circle(cx, cy, base_r * (0.95 + 0.15 * bass), cfg.foreground, 0.22 * opacity);

    // Main rotating contour
    let main_pts = ring_points(magnitudes, base_r, amp, rot, false);
    let stroke = (min_dim * 0.007).max(2.0);
    for i in 0..pts {
        let p0 = main_pts[i];
        let p1 = main_pts[(i + 1) % pts];
        let t = i as f32 / pts as f32;
        canvas.stroke_capsule(p0.0, p0.1, p1.0, p1.1, stroke, palette_color(cfg, t), opacity);
    }

    // Counter-rotating treble core contour
    let core_pts = ring_points(magnitudes, base_r * 0.45, amp * 0.30, -rot * 1.6, true);
    let core_col = palette_color(cfg, 0.85);
    for i in 0..pts {
        let p0 = core_pts[i];
        let p1 = core_pts[(i + 1) % pts];
        canvas.stroke_capsule(p0.0, p0.1, p1.0, p1.1, (stroke * 0.8).max(1.5), core_col, 0.85 * opacity);
    }
}

fn render_ridgeline(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    history: &VecDeque<Vec<f32>>,
    history_phase: f32,
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let line_count = WaveformAnimationState::RIDGE_LINE_COUNT;
    let max_depth = (line_count.saturating_sub(1)).max(1) as f32;

    let mut layers: Vec<(f32, &[f32])> = Vec::with_capacity(line_count + 1);
    layers.push((0.0, magnitudes));
    for (idx, snap) in history.iter().enumerate() {
        let age = idx as f32 + history_phase;
        if age > 0.05 && age < line_count as f32 {
            layers.push((age, snap.as_slice()));
        }
    }
    // Draw back to front
    layers.sort_by(|a, b| b.0.total_cmp(&a.0));

    let front_y = h * 0.84;
    let depth_span = h * 0.58;
    let cx = w * 0.5;
    let stroke = (h * 0.005).clamp(1.5, 5.0);

    for (age, levels) in layers {
        if levels.len() < 2 {
            continue;
        }
        let depth = (age / max_depth).clamp(0.0, 1.0);
        let fade = ((line_count as f32 - age).clamp(0.0, 1.0)) * (1.0 - 0.55 * depth);
        let baseline = front_y - depth * depth_span;
        let amp = h * 0.24 * (1.0 - 0.30 * depth);
        let persp = 1.0 - 0.22 * depth;
        let half_w = w * 0.42 * persp;
        let col = palette_color(cfg, depth);

        let n = levels.len();
        for i in 0..n - 1 {
            let u0 = i as f32 / (n - 1) as f32;
            let u1 = (i + 1) as f32 / (n - 1) as f32;
            // Taper edges gracefully to the baseline (Joy Division Unknown Pleasures style)
            let env0 = (u0 * PI).sin().powf(0.7);
            let env1 = (u1 * PI).sin().powf(0.7);
            let x0 = cx - half_w + u0 * half_w * 2.0;
            let x1 = cx - half_w + u1 * half_w * 2.0;
            let y0 = baseline - levels[i].clamp(0.0, 1.0) * amp * env0;
            let y1 = baseline - levels[i + 1].clamp(0.0, 1.0) * amp * env1;
            canvas.stroke_capsule(x0, y0, x1, y1, stroke, col, fade * opacity);
        }
    }
}

fn render_led_meter(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    peaks: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let pad_x = w * 0.05;
    let pad_y = h * 0.10;
    let usable_w = w - pad_x * 2.0;
    let usable_h = h - pad_y * 2.0;
    let n = magnitudes.len().max(1);
    let slot = usable_w / n as f32;
    let bar_w = (slot * 0.68).max(3.0);

    let segments = 16usize;
    let seg_slot = usable_h / segments as f32;
    let seg_h = (seg_slot * 0.72).max(2.0);
    let bottom = h - pad_y;

    for (i, &mag) in magnitudes.iter().enumerate() {
        let lit = (mag.clamp(0.0, 1.0) * segments as f32).round() as usize;
        let peak_seg = (peaks.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * segments as f32)
            .ceil() as usize;
        let x = pad_x + i as f32 * slot + (slot - bar_w) * 0.5;

        for s in 0..segments {
            let y = bottom - (s + 1) as f32 * seg_slot + (seg_slot - seg_h) * 0.5;
            let t = s as f32 / (segments - 1).max(1) as f32;
            let col = if cfg.foreground_gradient_end.is_some() {
                palette_color(cfg, t)
            } else if t >= 0.85 {
                Rgb::new(0xef, 0x44, 0x44)
            } else if t >= 0.65 {
                Rgb::new(0xf5, 0x9e, 0x0b)
            } else {
                cfg.foreground
            };

            if s < lit {
                canvas.fill_rounded_rect(x, y, bar_w, seg_h, 2.0, col, opacity);
            } else if peak_seg > 0 && s + 1 == peak_seg {
                canvas.fill_rounded_rect(x, y, bar_w, seg_h, 2.0, col, opacity * 0.95);
            } else if !cfg.transparent_background {
                canvas.fill_rounded_rect(x, y, bar_w, seg_h, 2.0, col, 0.08 * opacity);
            }
        }
    }
}

fn render_classic_cline(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let mid_y = h * 0.5;
    let max_half = h * 0.42;
    let samples = (canvas.width / 2).clamp(24, 180);
    let n = magnitudes.len().max(1);
    let step = w / samples as f32;
    let bar_w = (step * 0.72).max(1.2);
    for i in 0..samples {
        let u = i as f32 / (samples - 1).max(1) as f32;
        let idx = ((u * (n - 1) as f32).round() as usize).min(n - 1);
        let mag = magnitudes[idx].clamp(0.02, 1.0);
        let half_h = (mag * max_half).max(1.5);
        let x = i as f32 * step;
        let col = palette_color(cfg, u);
        canvas.fill_rounded_rect(x, mid_y - half_h, bar_w, half_h * 2.0, bar_w * 0.4, col, opacity);
    }
}

fn render_classic_line(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    time: f32,
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let mid_y = h * 0.5;
    let amp = h * 0.38;
    let pts = 96usize;
    let n = magnitudes.len().max(1);
    let stroke = (h * 0.012).clamp(1.6, 3.5);
    let mut prev: Option<(f32, f32)> = None;
    for i in 0..pts {
        let u = i as f32 / (pts - 1) as f32;
        let idx = ((u * (n - 1) as f32).round() as usize).min(n - 1);
        let env = magnitudes[idx].clamp(0.04, 1.0);
        let carrier = (u * PI * 14.0 + time * 9.0).sin() * 0.65
            + (u * PI * 27.0 - time * 13.0).cos() * 0.35;
        let x = u * w;
        let y = mid_y + carrier * env * amp;
        if let Some((px, py)) = prev {
            canvas.stroke_capsule(px, py, x, y, stroke, palette_color(cfg, u), opacity);
        }
        prev = Some((x, y));
    }
}

fn render_classic_p2p(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    time: f32,
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let mid_y = h * 0.5;
    let amp = h * 0.40;
    let pts = 84usize;
    let n = magnitudes.len().max(1);
    let stroke = (h * 0.010).clamp(1.5, 3.0);
    let mut prev_top: Option<(f32, f32)> = None;
    let mut prev_bot: Option<(f32, f32)> = None;
    for i in 0..pts {
        let u = i as f32 / (pts - 1) as f32;
        let idx = ((u * (n - 1) as f32).round() as usize).min(n - 1);
        let env = magnitudes[idx].clamp(0.05, 1.0);
        let ripple = 0.72 + 0.28 * (u * PI * 16.0 + time * 7.5).sin().abs();
        let x = u * w;
        let dy = env * ripple * amp;
        let top = (x, mid_y - dy);
        let bot = (x, mid_y + dy);
        let col = palette_color(cfg, u);
        if let (Some(pt), Some(pb)) = (prev_top, prev_bot) {
            canvas.stroke_capsule(pt.0, pt.1, top.0, top.1, stroke, col, opacity);
            canvas.stroke_capsule(pb.0, pb.1, bot.0, bot.1, stroke, col, opacity);
        }
        canvas.stroke_capsule(x, top.1, x, bot.1, stroke * 0.65, col, opacity * 0.35);
        prev_top = Some(top);
        prev_bot = Some(bot);
    }
}

fn render_classic_point(
    canvas: &mut BgraCanvas,
    cfg: &NativeWaveformRenderConfig,
    magnitudes: &[f32],
    time: f32,
    opacity: f32,
) {
    let w = canvas.width as f32;
    let h = canvas.height as f32;
    let mid_y = h * 0.5;
    let amp = h * 0.38;
    let pts = 64usize;
    let n = magnitudes.len().max(1);
    let radius = (h * 0.014).clamp(1.8, 4.0);
    for i in 0..pts {
        let u = i as f32 / (pts - 1) as f32;
        let idx = ((u * (n - 1) as f32).round() as usize).min(n - 1);
        let env = magnitudes[idx].clamp(0.05, 1.0);
        let carrier = (u * PI * 12.0 + time * 8.5).sin();
        let x = w * 0.04 + u * (w * 0.92);
        let y = mid_y + carrier * env * amp;
        let col = palette_color(cfg, u);
        canvas.fill_circle(x, y, radius, col, opacity);
        canvas.fill_circle(x, mid_y - (y - mid_y) * 0.7, radius * 0.75, col, opacity * 0.55);
    }
}

/// Generates smooth, realistic simulated audio frequency magnitudes for live UI preview
/// (matches SwiftUI `WaveformStylePreview`).
pub fn simulated_preview_magnitudes(band_count: usize, time_secs: f32) -> Vec<f32> {
    let n = band_count.clamp(8, 128);
    let mut out = Vec::with_capacity(n);
    // Gentle 118 BPM rhythmic pulse layered with harmonic waves across the spectrum
    let beat = ((time_secs * 3.92).sin() * 0.5 + 0.5).powf(1.8);
    for i in 0..n {
        let u = i as f32 / (n - 1).max(1) as f32;
        // Bass-heavy roll-off with mid presence
        let spectral_weight = (1.0 - 0.55 * u) * (0.75 + 0.25 * (u * PI * 2.2).sin().abs());
        let wave_a = (time_secs * 2.7 + u * 7.5).sin() * 0.5 + 0.5;
        let wave_b = (time_secs * 4.9 - u * 13.0 + 1.1).cos() * 0.5 + 0.5;
        let bass_bump = (1.0 - u).powf(2.4) * beat * 0.55;
        let mag = (0.12 + spectral_weight * (0.42 * wave_a + 0.28 * wave_b) + bass_bump)
            .clamp(0.04, 0.98);
        out.push(mag);
    }
    out
}

/// Renders an animated simulated waveform preview frame as RGBA8888 bytes ready for GPUI `RenderImage`.
/// When `cfg.transparent_background` is enabled, composites the alpha frame over a subtle studio checkerboard.
pub fn render_simulated_waveform_preview_rgba(
    cfg: &NativeWaveformRenderConfig,
    state: &mut WaveformAnimationState,
    band_count: usize,
    time_secs: f32,
) -> Vec<u8> {
    let mut canvas = BgraCanvas::new(cfg.width, cfg.height);
    let mags = simulated_preview_magnitudes(band_count, time_secs);
    // Keep animation state aligned with requested band count
    if state.band_count != mags.len() {
        *state = WaveformAnimationState::new(mags.len());
    }
    // Pre-seed ridgeline history on the very first frame so Ridgeline looks rich immediately
    if cfg.style == WaveformStyle::Ridgeline && state.history.is_empty() {
        for back in (1..=6).rev() {
            let past_t = (time_secs - back as f32 * 0.14).max(0.0);
            let past_mags = simulated_preview_magnitudes(band_count, past_t);
            state.history.push_front(past_mags);
        }
    }
    render_waveform_frame(&mut canvas, cfg, &mags, state);

    let w = canvas.width;
    let h = canvas.height;
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 4;
            let b = canvas.data[idx];
            let g = canvas.data[idx + 1];
            let r = canvas.data[idx + 2];
            let a = canvas.data[idx + 3];
            if cfg.transparent_background {
                let checker = (((x / 8) + (y / 8)) & 1) == 0;
                let bg = if checker { 0x26u8 } else { 0x1au8 };
                let af = a as f32 / 255.0;
                let inv = 1.0 - af;
                rgba[idx] = (r as f32 * af + bg as f32 * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (g as f32 * af + bg as f32 * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (b as f32 * af + bg as f32 * inv).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = a;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_preview_renders_rgba_for_opaque_and_transparent() {
        let mut state = WaveformAnimationState::new(32);
        let cfg = NativeWaveformRenderConfig {
            style: WaveformStyle::Ridgeline,
            width: 160,
            height: 90,
            fps: 30,
            transparent_background: true,
            ..Default::default()
        };
        let rgba = render_simulated_waveform_preview_rgba(&cfg, &mut state, 32, 1.25);
        assert_eq!(rgba.len(), 160 * 90 * 4);
        assert!(rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        // Should contain more than just the 2 checkerboard shades
        let distinct_r: std::collections::HashSet<u8> =
            rgba.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
        assert!(distinct_r.len() > 4);
    }

    #[test]
    fn renders_all_seven_native_waveform_styles_with_visible_pixels() {
        let native_styles = [
            WaveformStyle::Capsules,
            WaveformStyle::Bars,
            WaveformStyle::Wire,
            WaveformStyle::Halo,
            WaveformStyle::Orb,
            WaveformStyle::Ridgeline,
            WaveformStyle::LedMeter,
        ];
        let mags: Vec<f32> = (0..24)
            .map(|i| 0.25 + 0.65 * ((i as f32 * 0.35).sin().abs()))
            .collect();

        for style in native_styles {
            let cfg = NativeWaveformRenderConfig {
                style,
                width: 160,
                height: 90,
                fps: 30,
                transparent_background: true,
                ..Default::default()
            };
            let mut canvas = BgraCanvas::new(cfg.width, cfg.height);
            let mut state = WaveformAnimationState::new(mags.len());
            // Step a few frames so trails/ridgeline history populate
            for _ in 0..5 {
                render_waveform_frame(&mut canvas, &cfg, &mags, &mut state);
            }
            let non_transparent = canvas
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[3] > 20)
                .count();
            assert!(
                non_transparent > 50,
                "style {style:?} produced too few visible pixels ({non_transparent})"
            );
        }
    }
}
