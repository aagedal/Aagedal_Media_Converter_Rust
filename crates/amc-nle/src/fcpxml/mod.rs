pub(crate) mod time;
pub(crate) mod writer;

pub(crate) use writer::write_fcpxml_file;

/// Minimal stubs for FCP 11 color grading filter emitters (unused by AMC timeline export).
pub(crate) mod color {
    use crate::core::{ColorCurves, HueSatCurves, LumetriData};

    pub(crate) const FCP_COLOR_ADJUSTMENTS_UID: &str =
        "FxPlug:7E2022A5-202B-4EEB-A311-AC2B585D01B0";
    pub(crate) const FCP_COLOR_CURVES_UID: &str = "FxPlug:920273EF-948C-4556-8EB8-8EFEF7A34111";
    pub(crate) const FCP_HUE_SAT_CURVES_UID: &str = "FxPlug:23723AD7-62C4-4ED0-A8C6-FA5A2D7162E4";

    pub(crate) fn lumetri_has_basic_adjustments(_lum: &LumetriData) -> bool {
        false
    }

    pub(crate) fn lumetri_has_rgb_curves(_lum: &LumetriData) -> bool {
        false
    }

    pub(crate) fn lumetri_has_hue_sat_curves(_lum: &LumetriData) -> bool {
        false
    }

    pub(crate) fn write_color_adjustments_filter_xml(
        _lum: &LumetriData,
        _fx_rid: &str,
        _outside: bool,
        _inverted: bool,
        _pad: &str,
        _xml: &mut String,
    ) {
    }

    pub(crate) fn write_color_curves_filter_xml(
        _curves: &ColorCurves,
        _fx_rid: &str,
        _pad: &str,
        _xml: &mut String,
    ) {
    }

    pub(crate) fn write_hue_sat_curves_filter_xml(
        _hsl: &HueSatCurves,
        _fx_rid: &str,
        _pad: &str,
        _xml: &mut String,
    ) {
    }
}
