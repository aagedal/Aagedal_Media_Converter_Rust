pub(crate) mod audio;
pub(crate) mod binary;
pub(crate) mod state;
pub(crate) mod timemap;
pub(crate) mod writer;

pub(crate) use writer::write_drp_file;

/// Minimal stubs for DRX grade & Fusion/subtitle title encoders (unused by AMC timeline export).
pub(crate) mod grade {
    use crate::core::{EffectInstance, LumetriData};

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_grade_and_effects_body(
        _lumetri: &[LumetriData],
        _effects: &[EffectInstance],
        _enable_stabilization: bool,
        _in_frame: i64,
        _src_fps: f64,
        _seq_width: u32,
        _seq_height: u32,
    ) -> Option<Vec<u8>> {
        None
    }

    pub(crate) fn build_version_table_xml(_body: &[u8]) -> String {
        String::new()
    }
}

pub(crate) mod titles {
    use crate::core::{TextStyle, TitleData};

    pub(crate) fn encode_adjustment_clip_fields_blob() -> String {
        String::new()
    }

    pub(crate) fn encode_fusion_title_fields_blob(_name: &str, _template_id: &str) -> String {
        String::new()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_fusion_text_plus_composition(
        _text: &str,
        _style: &TextStyle,
        _dur_frames: i64,
        _width: u32,
        _height: u32,
        _fps: f64,
        _template_id: &str,
    ) -> String {
        String::new()
    }

    pub(crate) fn encode_rich_title_filter_bytes(_title: &TitleData) -> Vec<u8> {
        Vec::new()
    }

    pub(crate) fn encode_subtitle_fields_blob(_text: &str, _start: i64, _dur: i64) -> String {
        String::new()
    }
}
