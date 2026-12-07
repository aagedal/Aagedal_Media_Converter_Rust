use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// ASC CDL (Color Decision List) grade parameters captured on-set (Sony X-OCN / VENICE / FX9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AscCdl {
    pub slope: [f64; 3],
    pub offset: [f64; 3],
    pub power: [f64; 3],
    pub saturation: f64,
}

impl AscCdl {
    /// True when the values match the ASC CDL identity transform (suppressed when no grade was applied).
    pub fn is_identity(&self) -> bool {
        (self.slope[0] - 1.0).abs() < 1e-6
            && (self.slope[1] - 1.0).abs() < 1e-6
            && (self.slope[2] - 1.0).abs() < 1e-6
            && self.offset[0].abs() < 1e-6
            && self.offset[1].abs() < 1e-6
            && self.offset[2].abs() < 1e-6
            && (self.power[0] - 1.0).abs() < 1e-6
            && (self.power[1] - 1.0).abs() < 1e-6
            && (self.power[2] - 1.0).abs() < 1e-6
            && (self.saturation - 1.0).abs() < 1e-6
    }

    pub fn summary(&self) -> String {
        format!(
            "S({:.2},{:.2},{:.2}) O({:.2},{:.2},{:.2}) P({:.2},{:.2},{:.2}) Sat({:.2})",
            self.slope[0],
            self.slope[1],
            self.slope[2],
            self.offset[0],
            self.offset[1],
            self.offset[2],
            self.power[0],
            self.power[1],
            self.power[2],
            self.saturation
        )
    }
}

/// Camera & production slate metadata extracted from Sony NRT XML, EXIF, XMP, or QuickTime/BRAW.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraMetadata {
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub lens_model: Option<String>,
    pub firmware: Option<String>,
    pub capture_gamma: Option<String>,
    pub capture_color_primaries: Option<String>,
    pub recording_mode: Option<String>,
    pub capture_fps: Option<f64>,
    pub start_timecode: Option<String>,
    pub creation_date: Option<String>,
    pub time_zone: Option<String>,
    pub iso: Option<u32>,
    pub exposure_index: Option<u32>,
    pub shutter_angle: Option<f64>,
    pub shutter_time: Option<String>,
    pub f_number: Option<f64>,
    pub focal_length_mm: Option<f64>,
    pub white_balance_k: Option<u32>,
    pub nd_filter: Option<String>,
    pub video_codec_label: Option<String>,
    pub reel: Option<String>,
    pub scene: Option<String>,
    pub take: Option<String>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub gps_altitude: Option<f64>,
    pub asc_cdl: Option<AscCdl>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acquisition_groups: BTreeMap<String, String>,
}

impl CameraMetadata {
    pub fn is_empty(&self) -> bool {
        self.make.is_none()
            && self.model.is_none()
            && self.serial_number.is_none()
            && self.lens_model.is_none()
            && self.firmware.is_none()
            && self.creation_date.is_none()
            && self.time_zone.is_none()
            && self.capture_gamma.is_none()
            && self.capture_color_primaries.is_none()
            && self.recording_mode.is_none()
            && self.video_codec_label.is_none()
            && self.capture_fps.is_none()
            && self.start_timecode.is_none()
            && self.iso.is_none()
            && self.exposure_index.is_none()
            && self.shutter_angle.is_none()
            && self.shutter_time.is_none()
            && self.f_number.is_none()
            && self.focal_length_mm.is_none()
            && self.white_balance_k.is_none()
            && self.nd_filter.is_none()
            && self.reel.is_none()
            && self.scene.is_none()
            && self.take.is_none()
            && self.gps_latitude.is_none()
            && self.gps_longitude.is_none()
            && self.gps_altitude.is_none()
            && self.asc_cdl.is_none()
            && self.acquisition_groups.is_empty()
    }

    /// Merges non-empty fields from `other` without overwriting already populated values.
    pub fn merge_from(&mut self, other: &CameraMetadata) {
        macro_rules! fill {
            ($field:ident) => {
                if self.$field.is_none() {
                    self.$field = other.$field.clone();
                }
            };
        }
        fill!(make);
        fill!(model);
        fill!(serial_number);
        fill!(lens_model);
        fill!(firmware);
        fill!(capture_gamma);
        fill!(capture_color_primaries);
        fill!(recording_mode);
        fill!(capture_fps);
        fill!(start_timecode);
        fill!(creation_date);
        fill!(time_zone);
        fill!(iso);
        fill!(exposure_index);
        fill!(shutter_angle);
        fill!(shutter_time);
        fill!(f_number);
        fill!(focal_length_mm);
        fill!(white_balance_k);
        fill!(nd_filter);
        fill!(video_codec_label);
        fill!(reel);
        fill!(scene);
        fill!(take);
        fill!(gps_latitude);
        fill!(gps_longitude);
        fill!(gps_altitude);
        fill!(asc_cdl);
        for (k, v) in &other.acquisition_groups {
            self.acquisition_groups
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
    }
}
