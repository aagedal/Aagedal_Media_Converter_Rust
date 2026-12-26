pub(crate) mod text;
pub(crate) mod writer;

pub(crate) use writer::write_prproj_file;

/// Minimal stubs for Lumetri curve/wheel & AE mask encoders (unused by AMC timeline export).
pub(crate) mod lumetri {
    use crate::core::{ColorCurvePoint, ColorCurves, ColorWheel};

    pub(crate) fn encode_rgb_curves_param39(_curves: &ColorCurves) -> String {
        String::new()
    }

    pub(crate) fn encode_hue_sat_curve_520(_kind: u32, _pts: &[ColorCurvePoint]) -> String {
        String::new()
    }

    pub(crate) fn encode_color_wheels_param47(
        _shadows: Option<ColorWheel>,
        _midtones: Option<ColorWheel>,
        _highlights: Option<ColorWheel>,
    ) -> String {
        String::new()
    }
}

pub(crate) mod masks {
    use crate::core::MaskLayer;

    pub(crate) struct EmittedMask {
        pub(crate) subcomponent_id: u64,
        pub(crate) xml_objects: Vec<String>,
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_aemask2_subcomponent(
        _mask: &MaskLayer,
        _alloc: &mut dyn FnMut() -> u64,
        _mask_num: u32,
        _in_ticks: i64,
        _speed_factor: f64,
        _frame_w: f64,
        _frame_h: f64,
    ) -> Option<EmittedMask> {
        None
    }
}
