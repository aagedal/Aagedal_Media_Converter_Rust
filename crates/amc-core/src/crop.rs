use serde::{Deserialize, Serialize};

/// Aspect ratio a crop box is locked to. `CropRect::preset == None` means a free-form box.
///
/// `Original`, `Ratio4x5` and `Ratio239x1` are kept so saved queues and agent requests still
/// load; the crop controls offer Swift's set (`CropAspectPreset::ALL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CropAspectPreset {
    Original,
    Ratio16x9,
    Ratio9x16,
    Ratio1x1,
    Ratio4x5,
    Ratio4x3,
    Ratio239x1,
    Ratio21x9,
    Ratio3x2,
    Ratio3x4,
    Ratio2x3,
}

impl CropAspectPreset {
    /// Locked ratios offered by the crop controls, in Swift `AspectRatio` order (after Free).
    pub const ALL: &'static [CropAspectPreset] = &[
        Self::Ratio21x9,
        Self::Ratio16x9,
        Self::Ratio3x2,
        Self::Ratio4x3,
        Self::Ratio1x1,
        Self::Ratio3x4,
        Self::Ratio2x3,
        Self::Ratio9x16,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "None",
            Self::Ratio16x9 => "16:9",
            Self::Ratio9x16 => "9:16",
            Self::Ratio1x1 => "1:1",
            Self::Ratio4x5 => "4:5",
            Self::Ratio4x3 => "4:3",
            Self::Ratio239x1 => "2.39:1",
            Self::Ratio21x9 => "21:9",
            Self::Ratio3x2 => "3:2",
            Self::Ratio3x4 => "3:4",
            Self::Ratio2x3 => "2:3",
        }
    }

    /// Menu name (Swift `AspectRatio.displayName`).
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ratio1x1 => "1:1 (Square)",
            Self::Ratio9x16 => "9:16 (Vertical)",
            other => other.label(),
        }
    }

    /// Display width / height; `None` for `Original`.
    pub fn ratio(self) -> Option<f64> {
        match self {
            Self::Original => None,
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio9x16 => Some(9.0 / 16.0),
            Self::Ratio1x1 => Some(1.0),
            Self::Ratio4x5 => Some(4.0 / 5.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio239x1 => Some(2.39),
            Self::Ratio21x9 => Some(21.0 / 9.0),
            Self::Ratio3x2 => Some(3.0 / 2.0),
            Self::Ratio3x4 => Some(3.0 / 4.0),
            Self::Ratio2x3 => Some(2.0 / 3.0),
        }
    }
}

/// Normalized crop rectangle (`0.0..=1.0` relative to oriented frame dimensions).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CropRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub preset: Option<CropAspectPreset>,
}

impl CropRect {
    pub fn full() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            preset: Some(CropAspectPreset::Original),
        }
    }

    /// Computes a centered crop matching `aspect` for a source frame with dimensions `(src_w, src_h)`.
    pub fn centered_for_aspect(
        src_w: u32,
        src_h: u32,
        aspect: CropAspectPreset,
    ) -> Option<Self> {
        let target = aspect.ratio()?;
        let src_w = src_w.max(2) as f64;
        let src_h = src_h.max(2) as f64;
        let source_ratio = src_w / src_h;

        let (norm_w, norm_h) = if source_ratio > target {
            // Source is wider than target: crop left/right (pillarbox slice)
            ((target / source_ratio).clamp(0.05, 1.0), 1.0)
        } else {
            // Source is taller than target: crop top/bottom (letterbox slice)
            (1.0, (source_ratio / target).clamp(0.05, 1.0))
        };

        Some(Self {
            x: ((1.0 - norm_w) * 0.5).clamp(0.0, 1.0 - norm_w),
            y: ((1.0 - norm_h) * 0.5).clamp(0.0, 1.0 - norm_h),
            width: norm_w,
            height: norm_h,
            preset: Some(aspect),
        })
    }

    pub fn full_frame() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            preset: None,
        }
    }

    pub fn is_full_frame(&self) -> bool {
        self.x <= 0.001 && self.y <= 0.001 && self.width >= 0.999 && self.height >= 0.999
    }

    pub fn short_label(&self) -> String {
        if let Some(p) = self.preset
            && p != CropAspectPreset::Original
        {
            return p.label().to_string();
        }
        format!("{:.0}%×{:.0}%", self.width * 100.0, self.height * 100.0)
    }

    /// Builds an FFmpeg `crop=w:h:x:y` filter clause with even pixel dimensions for codec safety.
    pub fn to_ffmpeg_filter(&self, source_dimensions: Option<(u32, u32)>) -> Option<String> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return None;
        }
        if self.is_full_frame() {
            return None;
        }
        // The editor's limits (box size is independent of the display aspect), so the encode
        // matches the box the overlay and the X/Y/W/H fields show.
        let clamped = CropEditor::new(1.0).clamped(self);
        let (x, y, w, h) = (clamped.x, clamped.y, clamped.width, clamped.height);

        if let Some((src_w, src_h)) = source_dimensions
            && src_w >= 4
            && src_h >= 4
        {
            let px_w = (((src_w as f64 * w).round() as u32) & !1).clamp(2, src_w & !1);
            let px_h = (((src_h as f64 * h).round() as u32) & !1).clamp(2, src_h & !1);
            let max_x = src_w.saturating_sub(px_w);
            let max_y = src_h.saturating_sub(px_h);
            let px_x = (((src_w as f64 * x).round() as u32) & !1).min(max_x);
            let px_y = (((src_h as f64 * y).round() as u32) & !1).min(max_y);
            return Some(format!("crop={px_w}:{px_h}:{px_x}:{px_y}"));
        }

        Some(format!(
            "crop=trunc(iw*{w:.6}/2)*2:trunc(ih*{h:.6}/2)*2:trunc(iw*{x:.6}/2)*2:trunc(ih*{y:.6}/2)*2"
        ))
    }
}

/// Encoded size of an active crop on a `pixel_w`×`pixel_h` frame: the even-sized pixel area,
/// widened to square pixels for anamorphic sources (Swift `CropFrame.outputSize`).
/// Returns `(width, height, widened_to_square_pixels)`.
pub fn crop_output_size(
    rect: &CropRect,
    pixel_w: u32,
    pixel_h: u32,
    display_aspect_ratio: Option<f64>,
) -> (u32, u32, bool) {
    let pw = pixel_w.max(2);
    let ph = pixel_h.max(2);
    let w = (((pw as f64 * rect.width.clamp(0.0, 1.0)).round() as u32) & !1).clamp(2, pw & !1);
    let h = (((ph as f64 * rect.height.clamp(0.0, 1.0)).round() as u32) & !1).clamp(2, ph & !1);
    let par = display_aspect_ratio
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| d * ph as f64 / pw as f64)
        .unwrap_or(1.0);
    if (par - 1.0).abs() <= 0.01 {
        return (w, h, false);
    }
    let scaled = (w as f64 * par).round().max(1.0) as u32;
    (scaled.div_ceil(2).saturating_mul(2).max(2), h, true)
}

/// The part of the crop box a pointer interaction grabs (Swift `CropHandle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CropHandle {
    Move,
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl CropHandle {
    /// -1 when the left edge moves, 1 when the right edge moves, 0 when neither does.
    pub fn horizontal(self) -> i8 {
        match self {
            Self::TopLeft | Self::Left | Self::BottomLeft => -1,
            Self::TopRight | Self::Right | Self::BottomRight => 1,
            Self::Move | Self::Top | Self::Bottom => 0,
        }
    }

    /// -1 when the top edge moves, 1 when the bottom edge moves, 0 when neither does.
    pub fn vertical(self) -> i8 {
        match self {
            Self::TopLeft | Self::Top | Self::TopRight => -1,
            Self::BottomLeft | Self::Bottom | Self::BottomRight => 1,
            Self::Move | Self::Left | Self::Right => 0,
        }
    }
}

/// Pure crop-box geometry shared by the overlay, the crop panel and keyboard shortcuts
/// (port of Swift `CropEditor`).
///
/// Rects are normalized to the frame's pixel grid, but every shape decision is made in display
/// units (frame = `display_aspect_ratio` × 1), so ratios and "square" mean what the user sees for
/// square-pixel, anamorphic and rotated sources alike. Results keep the input's `preset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropEditor {
    display_aspect_ratio: f64,
}

/// Box in display units: x in `0..=display_aspect_ratio`, y in `0..=1`.
#[derive(Debug, Clone, Copy)]
struct CropBox {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl CropBox {
    fn width(&self) -> f64 {
        self.max_x - self.min_x
    }
    fn height(&self) -> f64 {
        self.max_y - self.min_y
    }
    fn mid_x(&self) -> f64 {
        (self.min_x + self.max_x) / 2.0
    }
    fn mid_y(&self) -> f64 {
        (self.min_y + self.max_y) / 2.0
    }
}

/// `min(max(value, lower), max(lower, upper))`, which never panics when the bounds cross.
fn clamp_soft(value: f64, lower: f64, upper: f64) -> f64 {
    value.max(lower).min(lower.max(upper))
}

impl CropEditor {
    /// Smallest box side, as a fraction of the frame.
    pub const MINIMUM_FRACTION: f64 = 0.02;

    pub fn new(display_aspect_ratio: f64) -> Self {
        Self {
            display_aspect_ratio: if display_aspect_ratio.is_finite() && display_aspect_ratio > 0.0 {
                display_aspect_ratio
            } else {
                16.0 / 9.0
            },
        }
    }

    pub fn display_aspect_ratio(&self) -> f64 {
        self.display_aspect_ratio
    }

    fn frame_width(&self) -> f64 {
        self.display_aspect_ratio
    }

    fn min_width(&self) -> f64 {
        Self::MINIMUM_FRACTION * self.frame_width()
    }

    fn min_height(&self) -> f64 {
        Self::MINIMUM_FRACTION
    }

    fn display_box(&self, rect: &CropRect) -> CropBox {
        let r = self.clamped(rect);
        CropBox {
            min_x: r.x * self.frame_width(),
            min_y: r.y,
            max_x: (r.x + r.width) * self.frame_width(),
            max_y: r.y + r.height,
        }
    }

    fn rect_from_box(&self, b: CropBox, preset: Option<CropAspectPreset>) -> CropRect {
        self.clamped(&CropRect {
            x: b.min_x / self.frame_width(),
            y: b.min_y,
            width: b.width() / self.frame_width(),
            height: b.height(),
            preset,
        })
    }

    /// Display-space aspect ratio (width / height) of a normalized rect.
    pub fn display_aspect_ratio_of(&self, rect: &CropRect) -> f64 {
        if rect.height > 0.0 {
            rect.width / rect.height * self.display_aspect_ratio
        } else {
            self.display_aspect_ratio
        }
    }

    /// Makes any rect valid: finite, at least the minimum size and inside the frame.
    pub fn clamped(&self, rect: &CropRect) -> CropRect {
        let finite = |v: f64, fallback: f64| if v.is_finite() { v } else { fallback };
        let width = clamp_soft(finite(rect.width, 1.0), Self::MINIMUM_FRACTION, 1.0);
        let height = clamp_soft(finite(rect.height, 1.0), Self::MINIMUM_FRACTION, 1.0);
        CropRect {
            x: clamp_soft(finite(rect.x, 0.0), 0.0, 1.0 - width),
            y: clamp_soft(finite(rect.y, 0.0), 0.0, 1.0 - height),
            width,
            height,
            preset: rect.preset,
        }
    }

    /// Translates the box by a normalized delta, stopping at the frame edges.
    pub fn moved(&self, rect: &CropRect, dx: f64, dy: f64) -> CropRect {
        let r = self.clamped(rect);
        CropRect {
            x: clamp_soft(r.x + dx, 0.0, 1.0 - r.width),
            y: clamp_soft(r.y + dy, 0.0, 1.0 - r.height),
            ..r
        }
    }

    /// Centers the box in the frame without changing its size.
    pub fn centered(&self, rect: &CropRect) -> CropRect {
        let r = self.clamped(rect);
        CropRect {
            x: (1.0 - r.width) / 2.0,
            y: (1.0 - r.height) / 2.0,
            ..r
        }
    }

    /// Resizes `start` by dragging `handle` by a normalized `(dx, dy)`.
    ///
    /// The edges opposite the handle stay put (or the center, with `from_center`); moving edges
    /// stop at the frame and at the minimum size instead of pushing the box around. With an
    /// `aspect_ratio` (display width / height), corners follow whichever axis makes the box
    /// larger, and edge handles grow the perpendicular axis around its center.
    pub fn resized(
        &self,
        start: &CropRect,
        handle: CropHandle,
        dx: f64,
        dy: f64,
        from_center: bool,
        aspect_ratio: Option<f64>,
    ) -> CropRect {
        if handle == CropHandle::Move {
            return self.moved(start, dx, dy);
        }
        let preset = start.preset;
        let sb = self.display_box(start);
        let fw = self.frame_width();
        let dx = dx * fw;
        let h = f64::from(handle.horizontal());
        let v = f64::from(handle.vertical());

        let Some(ratio) = aspect_ratio.filter(|r| r.is_finite() && *r > 0.0) else {
            let mut result = sb;
            if h != 0.0 {
                (result.min_x, result.max_x) =
                    resize_axis(sb.min_x, sb.max_x, dx, h, from_center, self.min_width(), fw);
            }
            if v != 0.0 {
                (result.min_y, result.max_y) =
                    resize_axis(sb.min_y, sb.max_y, dy, v, from_center, self.min_height(), 1.0);
            }
            return self.rect_from_box(result, preset);
        };

        // Proposed size along each axis the pointer controls.
        let growth = if from_center { 2.0 } else { 1.0 };
        let width_from_x = (h != 0.0).then(|| sb.width() + growth * h * dx);
        let height_from_y = (v != 0.0).then(|| sb.height() + growth * v * dy);
        let mut width = match (width_from_x, height_from_y) {
            (Some(w), Some(ht)) => w.max(ht * ratio),
            (Some(w), None) => w,
            (None, Some(ht)) => ht * ratio,
            (None, None) => sb.width(),
        };

        // Room available while keeping the anchor (opposite edge or center) fixed.
        let (available_width, available_height) = if from_center {
            (
                2.0 * sb.mid_x().min(fw - sb.mid_x()),
                2.0 * sb.mid_y().min(1.0 - sb.mid_y()),
            )
        } else {
            (
                if h > 0.0 {
                    fw - sb.min_x
                } else if h < 0.0 {
                    sb.max_x
                } else {
                    fw
                },
                if v > 0.0 {
                    1.0 - sb.min_y
                } else if v < 0.0 {
                    sb.max_y
                } else {
                    1.0
                },
            )
        };
        let max_width = available_width.min(available_height * ratio);
        let minimum_width = self.min_width().max(self.min_height() * ratio);
        width = width.max(minimum_width).min(max_width);
        let height = width / ratio;

        let (min_x, min_y) = if from_center {
            (sb.mid_x() - width / 2.0, sb.mid_y() - height / 2.0)
        } else {
            (
                if h > 0.0 {
                    sb.min_x
                } else if h < 0.0 {
                    sb.max_x - width
                } else {
                    clamp_soft(sb.mid_x() - width / 2.0, 0.0, fw - width)
                },
                if v > 0.0 {
                    sb.min_y
                } else if v < 0.0 {
                    sb.max_y - height
                } else {
                    clamp_soft(sb.mid_y() - height / 2.0, 0.0, 1.0 - height)
                },
            )
        };
        self.rect_from_box(
            CropBox {
                min_x,
                min_y,
                max_x: min_x + width,
                max_y: min_y + height,
            },
            preset,
        )
    }

    /// Reshapes the box to a display aspect ratio, keeping its center and area where the frame
    /// allows. Choosing a ratio for an uncropped frame therefore gives the largest box that fits.
    pub fn fitted(&self, rect: &CropRect, aspect_ratio: f64) -> CropRect {
        if !(aspect_ratio.is_finite() && aspect_ratio > 0.0) {
            return self.clamped(rect);
        }
        let sb = self.display_box(rect);
        let area = sb.width() * sb.height();
        self.sized((area * aspect_ratio).sqrt(), aspect_ratio, sb, rect.preset)
    }

    /// Scales the box around its center. A locked ratio is kept exactly; a free box keeps its
    /// shape until one side reaches the frame, after which only the other side keeps growing.
    pub fn scaled(&self, rect: &CropRect, factor: f64, aspect_ratio: Option<f64>) -> CropRect {
        if !(factor.is_finite() && factor > 0.0) {
            return self.clamped(rect);
        }
        let sb = self.display_box(rect);
        if let Some(ratio) = aspect_ratio.filter(|r| r.is_finite() && *r > 0.0) {
            return self.sized(sb.width() * factor, ratio, sb, rect.preset);
        }
        let width = clamp_soft(sb.width() * factor, self.min_width(), self.frame_width());
        let height = clamp_soft(sb.height() * factor, self.min_height(), 1.0);
        self.rect_from_box(self.centered_box(width, height, sb), rect.preset)
    }

    /// Applies a typed pixel size under an aspect-ratio lock: the edited dimension wins and the
    /// other follows. The box keeps its origin unless it would leave the frame.
    pub fn matching(&self, rect: &CropRect, aspect_ratio: f64, keeping_width: bool) -> CropRect {
        if !(aspect_ratio.is_finite() && aspect_ratio > 0.0) {
            return self.clamped(rect);
        }
        let sb = self.display_box(rect);
        let fw = self.frame_width();
        let mut width = if keeping_width {
            sb.width()
        } else {
            sb.height() * aspect_ratio
        };
        width = width
            .max(self.min_width().max(self.min_height() * aspect_ratio))
            .min(fw.min(aspect_ratio));
        let height = width / aspect_ratio;
        let min_x = clamp_soft(sb.min_x, 0.0, fw - width);
        let min_y = clamp_soft(sb.min_y, 0.0, 1.0 - height);
        self.rect_from_box(
            CropBox {
                min_x,
                min_y,
                max_x: min_x + width,
                max_y: min_y + height,
            },
            rect.preset,
        )
    }

    fn sized(
        &self,
        proposed: f64,
        aspect_ratio: f64,
        around: CropBox,
        preset: Option<CropAspectPreset>,
    ) -> CropRect {
        let max_width = self.frame_width().min(aspect_ratio);
        let width = proposed
            .max(self.min_width().max(self.min_height() * aspect_ratio))
            .min(max_width);
        self.rect_from_box(self.centered_box(width, width / aspect_ratio, around), preset)
    }

    /// A box of the given size centered on `around`, shifted (not shrunk) to stay in the frame.
    fn centered_box(&self, width: f64, height: f64, around: CropBox) -> CropBox {
        let min_x = clamp_soft(around.mid_x() - width / 2.0, 0.0, self.frame_width() - width);
        let min_y = clamp_soft(around.mid_y() - height / 2.0, 0.0, 1.0 - height);
        CropBox {
            min_x,
            min_y,
            max_x: min_x + width,
            max_y: min_y + height,
        }
    }
}

fn resize_axis(
    lower: f64,
    upper: f64,
    delta: f64,
    direction: f64,
    from_center: bool,
    minimum: f64,
    limit: f64,
) -> (f64, f64) {
    if from_center {
        let center = (lower + upper) / 2.0;
        let max_half = center.min(limit - center);
        let half = ((upper - lower) / 2.0 + direction * delta)
            .max(minimum / 2.0)
            .min(max_half);
        return (center - half, center + half);
    }
    if direction > 0.0 {
        return (lower, (upper + delta).max(lower + minimum).min(limit));
    }
    ((lower + delta).min(upper - minimum).max(0.0), upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f64 = 1e-9;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CropRect {
        CropRect {
            x,
            y,
            width,
            height,
            preset: None,
        }
    }

    #[test]
    fn editor_edge_drag_past_the_frame_keeps_the_opposite_edge() {
        let ed = CropEditor::new(16.0 / 9.0);
        let start = rect(0.2, 0.2, 0.5, 0.5);
        let left = ed.resized(&start, CropHandle::Left, -0.3, 0.0, false, None);
        assert!((left.x).abs() < EPS);
        assert!((left.x + left.width - 0.7).abs() < EPS);
        let past = ed.resized(&start, CropHandle::Left, 0.9, 0.0, false, None);
        assert!((past.width - CropEditor::MINIMUM_FRACTION).abs() < EPS);
        assert!((past.x + past.width - 0.7).abs() < EPS);
    }

    #[test]
    fn editor_center_resize_is_symmetric_and_stops_at_nearest_edge() {
        let ed = CropEditor::new(16.0 / 9.0);
        let r = ed.resized(&rect(0.1, 0.25, 0.4, 0.5), CropHandle::Right, 0.3, 0.0, true, None);
        assert!(r.x.abs() < EPS);
        assert!((r.width - 0.6).abs() < EPS);
        assert!((r.y - 0.25).abs() < EPS);
    }

    #[test]
    fn editor_locked_corners_keep_ratio_and_anchor() {
        let ed = CropEditor::new(16.0 / 9.0);
        let start = rect(0.1, 0.1, 0.3, 0.3);
        let ratio = ed.display_aspect_ratio_of(&start);
        let r = ed.resized(&start, CropHandle::BottomRight, 0.0, 0.2, false, Some(ratio));
        assert!((r.height - 0.5).abs() < EPS);
        assert!((ed.display_aspect_ratio_of(&r) - ratio).abs() < 1e-6);
        assert!((r.x - 0.1).abs() < EPS && (r.y - 0.1).abs() < EPS);

        let stop = ed.resized(&rect(0.5, 0.5, 0.2, 0.2), CropHandle::BottomRight, 1.0, 1.0, false, Some(1.0));
        assert!((stop.x - 0.5).abs() < EPS && (stop.y - 0.5).abs() < EPS);
        assert!((stop.y + stop.height - 1.0).abs() < EPS);
        assert!((ed.display_aspect_ratio_of(&stop) - 1.0).abs() < 1e-6);

        let tl = ed.resized(&rect(0.4, 0.4, 0.2, 0.2), CropHandle::TopLeft, -0.1, -0.3, false, Some(1.0));
        assert!((tl.x + tl.width - 0.6).abs() < EPS);
        assert!((tl.y + tl.height - 0.6).abs() < EPS);
    }

    #[test]
    fn editor_locked_edge_grows_perpendicular_axis_inside_frame() {
        let ed = CropEditor::new(16.0 / 9.0);
        let r = ed.resized(&rect(0.3, 0.0, 0.2, 0.2), CropHandle::Right, 0.2, 0.0, false, Some(16.0 / 9.0));
        assert!((r.x - 0.3).abs() < EPS);
        assert!((r.width - 0.4).abs() < EPS);
        assert!((r.height - 0.4).abs() < EPS);
        assert!(r.y >= 0.0);
    }

    #[test]
    fn editor_fits_scales_matches_clamps_and_centers() {
        let ed = CropEditor::new(16.0 / 9.0);
        let square = ed.fitted(&CropRect::full_frame(), 1.0);
        assert!((square.height - 1.0).abs() < EPS);
        assert!((square.width - 9.0 / 16.0).abs() < EPS);
        assert!((square.x - (1.0 - 9.0 / 16.0) / 2.0).abs() < EPS);

        let start = ed.fitted(&rect(0.3, 0.3, 0.3, 0.3), 1.0);
        let scaled = ed.scaled(&start, 1.5, Some(1.0));
        assert!((ed.display_aspect_ratio_of(&scaled) - 1.0).abs() < 1e-6);
        assert!((scaled.width - start.width * 1.5).abs() < EPS);

        let m = ed.matching(&rect(0.1, 0.1, 0.5, 0.3), 1.0, true);
        assert!((m.width - 0.5).abs() < EPS);
        assert!((ed.display_aspect_ratio_of(&m) - 1.0).abs() < 1e-6);
        let mh = ed.matching(&rect(0.1, 0.1, 0.5, 0.3), 1.0, false);
        assert!((mh.height - 0.3).abs() < EPS);

        let repaired = ed.clamped(&rect(-0.5, f64::NAN, 1.5, 0.0));
        assert_eq!(repaired, rect(0.0, 0.0, 1.0, CropEditor::MINIMUM_FRACTION));

        let centered = ed.centered(&rect(0.0, 0.0, 0.4, 0.2));
        assert!((centered.x - 0.3).abs() < EPS && (centered.y - 0.4).abs() < EPS);
    }

    #[test]
    fn square_lock_on_anamorphic_source_uses_display_aspect() {
        // 1440x1080 stored with 4:3 pixels displays as 16:9: a square box is 810 px wide.
        let ed = CropEditor::new(16.0 / 9.0);
        let square = ed.fitted(&CropRect::full_frame(), 1.0);
        assert_eq!((square.width * 1440.0).round() as u32, 810);
        assert_eq!((square.height * 1080.0).round() as u32, 1080);
    }

    #[test]
    fn output_size_is_even_and_square_pixel_for_anamorphic() {
        let half = rect(0.0, 0.0, 0.5, 0.5);
        assert_eq!(crop_output_size(&half, 1920, 1080, None), (960, 540, false));
        let ed = CropEditor::new(16.0 / 9.0);
        let square = ed.fitted(&CropRect::full_frame(), 1.0);
        assert_eq!(crop_output_size(&square, 1440, 1080, Some(16.0 / 9.0)), (1080, 1080, true));
    }

    #[test]
    fn editor_never_panics_on_edge_rects() {
        let ed = CropEditor::new(16.0 / 9.0);
        let edge = rect(0.92, 0.92, 0.08, 0.08);
        for handle in [
            CropHandle::TopLeft,
            CropHandle::BottomRight,
            CropHandle::Left,
            CropHandle::Bottom,
            CropHandle::Move,
        ] {
            for lock in [None, Some(1.0), Some(21.0 / 9.0)] {
                for from_center in [false, true] {
                    let r = ed.resized(&edge, handle, 0.5, -0.7, from_center, lock);
                    assert!(r.x >= 0.0 && r.y >= 0.0);
                    assert!(r.x + r.width <= 1.0 + EPS && r.y + r.height <= 1.0 + EPS);
                }
            }
        }
    }

    #[test]
    fn legacy_presets_still_deserialize() {
        for p in [CropAspectPreset::Original, CropAspectPreset::Ratio4x5, CropAspectPreset::Ratio239x1] {
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<CropAspectPreset>(&json).unwrap(), p);
        }
        assert_eq!(CropAspectPreset::ALL.len(), 8);
        assert_eq!(CropAspectPreset::Ratio1x1.display_name(), "1:1 (Square)");
    }

    #[test]
    fn centered_9x16_crop_on_1080p_produces_exact_vertical_frame() {
        let crop = CropRect::centered_for_aspect(1920, 1080, CropAspectPreset::Ratio9x16).unwrap();
        let filter = crop.to_ffmpeg_filter(Some((1920, 1080))).unwrap();
        assert_eq!(filter, "crop=608:1080:656:0");
    }

    #[test]
    fn centered_239_crop_on_1080p_crops_top_and_bottom() {
        let crop = CropRect::centered_for_aspect(1920, 1080, CropAspectPreset::Ratio239x1).unwrap();
        let filter = crop.to_ffmpeg_filter(Some((1920, 1080))).unwrap();
        assert_eq!(filter, "crop=1920:802:0:138");
    }

    #[test]
    fn narrow_crop_at_the_edge_encodes_the_box_the_editor_shows() {
        // 3% wide at x = 97%: the editor allows boxes down to 2%, so the encode must not widen it.
        let crop = CropRect {
            x: 0.97,
            y: 0.0,
            width: 0.03,
            height: 1.0,
            preset: None,
        };
        let shown = CropEditor::new(16.0 / 9.0).clamped(&crop);
        assert_eq!((shown.x, shown.width), (0.97, 0.03));
        assert_eq!(
            crop.to_ffmpeg_filter(Some((1920, 1080))).unwrap(),
            "crop=58:1080:1862:0"
        );

        let smallest = CropRect {
            x: 0.5,
            y: 0.98,
            width: CropEditor::MINIMUM_FRACTION,
            height: CropEditor::MINIMUM_FRACTION,
            preset: None,
        };
        assert_eq!(
            smallest.to_ffmpeg_filter(Some((1920, 1080))).unwrap(),
            "crop=38:22:960:1058"
        );
    }

    #[test]
    fn non_finite_crop_returns_none_without_panicking() {
        let nan_crop = CropRect {
            x: f64::NAN,
            y: 0.0,
            width: 0.5,
            height: 0.5,
            preset: None,
        };
        assert!(nan_crop.to_ffmpeg_filter(Some((1920, 1080))).is_none());

        let inf_crop = CropRect {
            x: 0.0,
            y: 0.0,
            width: f64::INFINITY,
            height: 0.5,
            preset: None,
        };
        assert!(inf_crop.to_ffmpeg_filter(None).is_none());
    }
}
