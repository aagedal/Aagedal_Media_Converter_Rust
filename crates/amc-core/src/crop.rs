use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CropAspectPreset {
    Original,
    Ratio16x9,
    Ratio9x16,
    Ratio1x1,
    Ratio4x5,
    Ratio4x3,
    Ratio239x1,
}

impl CropAspectPreset {
    pub const ALL: &'static [CropAspectPreset] = &[
        Self::Original,
        Self::Ratio16x9,
        Self::Ratio9x16,
        Self::Ratio1x1,
        Self::Ratio4x5,
        Self::Ratio4x3,
        Self::Ratio239x1,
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
        }
    }

    pub fn ratio(self) -> Option<f64> {
        match self {
            Self::Original => None,
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio9x16 => Some(9.0 / 16.0),
            Self::Ratio1x1 => Some(1.0),
            Self::Ratio4x5 => Some(4.0 / 5.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Ratio239x1 => Some(2.39),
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
        let x = self.x.clamp(0.0, 0.95);
        let y = self.y.clamp(0.0, 0.95);
        let w = self.width.clamp(0.05, 1.0 - x);
        let h = self.height.clamp(0.05, 1.0 - y);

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

#[cfg(test)]
mod tests {
    use super::*;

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
