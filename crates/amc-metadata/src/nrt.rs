use crate::camera::{AscCdl, CameraMetadata};
use crate::xmp::{parse_xml_attributes, xml_unescape};
use std::path::Path;

/// Parses Sony NonRealTimeMeta (RDD-18 / XDCAM / FX3 / FX6 / FX9 / VENICE / X-OCN) XML metadata.
pub fn parse_sony_nrt_xml(xml: &str) -> Option<CameraMetadata> {
    if !xml.contains("NonRealTimeMeta") && !xml.contains("AcquisitionRecord") {
        return None;
    }

    let mut cam = CameraMetadata::default();

    // <Device manufacturer="Sony" modelName="PXW-FX9" serialNo="012345" />
    if let Some(attrs) = find_element_attrs(xml, "Device") {
        for (k, v) in attrs {
            let v = xml_unescape(&v);
            match k.as_str() {
                "manufacturer" => cam.make = non_empty(v),
                "modelName" => cam.model = non_empty(v),
                "serialNo" => cam.serial_number = non_empty(v),
                _ => {}
            }
        }
    }

    // <Lens modelName="..." /> or <LensUnitMetadata><LensModelName>...</LensModelName>
    if let Some(attrs) = find_element_attrs(xml, "Lens") {
        for (k, v) in attrs {
            if k == "modelName" {
                cam.lens_model = non_empty(xml_unescape(&v));
            }
        }
    }
    if cam.lens_model.is_none()
        && let Some(text) = find_element_text(xml, "LensModelName")
    {
        cam.lens_model = non_empty(text);
    }

    // <CreationDate value="2026-06-01T14:30:00+02:00" />
    if let Some(attrs) = find_element_attrs(xml, "CreationDate") {
        for (k, v) in attrs {
            if k == "value" {
                cam.creation_date = non_empty(xml_unescape(&v));
            }
        }
    }

    if let Some(tz) = find_element_text(xml, "TimeZone") {
        cam.time_zone = non_empty(tz);
    }

    // <RecordingMode type="normal" />
    if let Some(attrs) = find_element_attrs(xml, "RecordingMode") {
        for (k, v) in attrs {
            if k == "type" {
                cam.recording_mode = non_empty(xml_unescape(&v));
            }
        }
    }

    // <VideoFrame videoCodec="..." captureFps="25.00p" ... />
    if let Some(attrs) = find_element_attrs(xml, "VideoFrame") {
        for (k, v) in attrs {
            let v = xml_unescape(&v);
            match k.as_str() {
                "videoCodec" => cam.video_codec_label = non_empty(v),
                "captureFps" => {
                    let clean = v.trim_end_matches(['p', 'i', 'P', 'I']);
                    cam.capture_fps = clean.parse::<f64>().ok();
                }
                _ => {}
            }
        }
    }

    // <LtcChangeTable><LtcChange frameCount="0" value="01234500" ... /></LtcChangeTable>
    {
        let mut rest = xml;
        while let Some(pos) = rest.find("<LtcChange") {
            let after = &rest[pos + "<LtcChange".len()..];
            let next_byte = after.as_bytes().first().copied();
            if !matches!(next_byte, Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')) {
                rest = after;
                continue;
            }
            let Some(gt) = after.find('>') else { break };
            let ltc_attrs = parse_xml_attributes(&after[..gt]);
            let mut is_start = false;
            let mut raw_tc = None;
            for (k, v) in ltc_attrs {
                if (k == "frameCount" && v == "0")
                    || (k == "status" && v.eq_ignore_ascii_case("start"))
                {
                    is_start = true;
                } else if k == "value" {
                    raw_tc = Some(v);
                }
            }
            if is_start
                && let Some(tc_val) = raw_tc
                && let Some(decoded) = decode_sony_ltc_timecode(&tc_val)
            {
                cam.start_timecode = Some(decoded);
                break;
            }
            rest = &after[gt + 1..];
        }
    }

    // Harvest all <Item name="..." value="..." /> entries inside <AcquisitionRecord>
    let mut rest = xml;
    while let Some(pos) = rest.find("<Item ") {
        let after = &rest[pos + "<Item ".len()..];
        let Some(gt) = after.find('>') else { break };
        let attrs = parse_xml_attributes(&after[..gt]);
        let mut name = None;
        let mut value = None;
        for (k, v) in attrs {
            match k.as_str() {
                "name" => name = Some(xml_unescape(&v)),
                "value" => value = Some(xml_unescape(&v)),
                _ => {}
            }
        }
        if let (Some(n), Some(v)) = (name, value)
            && !v.trim().is_empty()
        {
            match n.as_str() {
                "CaptureGammaEquation" => cam.capture_gamma = Some(v.clone()),
                "CaptureColorPrimaries" => cam.capture_color_primaries = Some(v.clone()),
                "ExposureIndex" => cam.exposure_index = parse_leading_u32(&v),
                "ISOSensitivity" => cam.iso = parse_leading_u32(&v),
                "ShutterAngle" => cam.shutter_angle = parse_leading_f64(&v),
                "ShutterSpeedTime" => cam.shutter_time = Some(v.clone()),
                "WhiteBalance" => cam.white_balance_k = parse_leading_u32(&v),
                "NeutralDensityFilter" | "NDFilter" => cam.nd_filter = Some(v.clone()),
                "LensModelName" if cam.lens_model.is_none() => cam.lens_model = Some(v.clone()),
                _ => {}
            }
            cam.acquisition_groups.insert(n, v);
        }
        rest = &after[gt + 1..];
    }

    // Parse ASC CDL if present in <SOPNode> / <SatNode>
    if let (Some(slope_s), Some(offset_s), Some(power_s)) = (
        find_element_text(xml, "Slope"),
        find_element_text(xml, "Offset"),
        find_element_text(xml, "Power"),
    ) && let (Some(slope), Some(offset), Some(power)) = (
        parse_triple(&slope_s),
        parse_triple(&offset_s),
        parse_triple(&power_s),
    ) {
        let sat = find_element_text(xml, "Saturation")
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(1.0);
        let cdl = AscCdl {
            slope,
            offset,
            power,
            saturation: sat,
        };
        if !cdl.is_identity() {
            cam.asc_cdl = Some(cdl);
        }
    }

    (!cam.is_empty()).then_some(cam)
}

/// Searches for a Sony NonRealTimeMeta XML sidecar next to an MP4/MOV/MXF clip
/// (`<stem>M01.XML`, `<stem>M01.xml`, `<stem>.XML`, `<stem>.xml`).
pub fn find_sony_nrt_sidecar(media_path: &Path) -> Option<CameraMetadata> {
    let parent = media_path.parent()?;
    let stem = media_path.file_stem()?.to_str()?;
    let candidates = [
        parent.join(format!("{stem}M01.XML")),
        parent.join(format!("{stem}M01.xml")),
        parent.join(format!("{stem}.XML")),
        parent.join(format!("{stem}.xml")),
    ];
    for c in candidates {
        if c.is_file()
            && let Some(raw) = crate::read_bounded_utf8_sidecar(&c, 16 * 1024 * 1024)
            && let Some(cam) = parse_sony_nrt_xml(&raw)
        {
            return Some(cam);
        }
    }
    None
}

/// Decodes Sony's 8-digit reversed-BCD LTC timecode string (`FFSSMMHH` -> `HH:MM:SS:FF`).
fn decode_sony_ltc_timecode(raw: &str) -> Option<String> {
    let clean = raw.trim();
    if clean.len() == 8 && clean.bytes().all(|b| b.is_ascii_digit()) {
        let ff = &clean[0..2];
        let ss = &clean[2..4];
        let mm = &clean[4..6];
        let hh = &clean[6..8];
        return Some(format!("{hh}:{mm}:{ss}:{ff}"));
    }
    if clean.len() == 11 && clean.contains(':') {
        return Some(clean.to_string());
    }
    None
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn parse_leading_u32(s: &str) -> Option<u32> {
    let digits: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn parse_leading_f64(s: &str) -> Option<f64> {
    let num: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    num.parse().ok()
}

fn parse_triple(s: &str) -> Option<[f64; 3]> {
    let nums: Vec<f64> = s
        .split_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if nums.len() == 3 {
        Some([nums[0], nums[1], nums[2]])
    } else {
        None
    }
}

fn find_element_attrs(xml: &str, tag: &str) -> Option<Vec<(String, String)>> {
    let needle = format!("<{tag}");
    let mut search = xml;
    while let Some(pos) = search.find(&needle) {
        let after = &search[pos + needle.len()..];
        if after
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        {
            let gt = after.find('>')?;
            return Some(parse_xml_attributes(&after[..gt]));
        }
        search = after;
    }
    None
}

fn find_element_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut search = xml;
    while let Some(pos) = search.find(&open) {
        let after = &search[pos + open.len()..];
        if after
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        {
            let gt = after.find('>')?;
            if gt > 0 && after.as_bytes()[gt - 1] == b'/' {
                search = &after[gt + 1..];
                continue;
            }
            let body = &after[gt + 1..];
            let end = body.find(&close)?;
            return Some(xml_unescape(body[..end].trim()));
        }
        search = after;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sony_nrt_xml_with_acquisition_record_and_cdl() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<NonRealTimeMeta xmlns="urn:schemas-professionalDisc:nonRealTimeMeta:ver.2.00">
  <CreationDate value="2026-06-12T10:20:30+02:00"/>
  <VideoFormat>
    <VideoFrame videoCodec="F55_X-OCN_LT_8.6K_3:2" captureFps="25.00p"/>
  </VideoFormat>
  <LtcChangeTable tcFps="25">
    <LtcChange frameCount="0" value="00153001" status="increment"/>
  </LtcChangeTable>
  <Device manufacturer="Sony" modelName="PXW-FX9" serialNo="998877"/>
  <RecordingMode type="normal"/>
  <AcquisitionRecord>
    <Group name="CameraUnitMetadataSet">
      <Item name="CaptureGammaEquation" value="SLog3"/>
      <Item name="CaptureColorPrimaries" value="S-Gamut3.Cine"/>
      <Item name="ExposureIndex" value="800"/>
      <Item name="WhiteBalance" value="5600K"/>
      <Item name="ShutterAngle" value="180.0"/>
    </Group>
  </AcquisitionRecord>
  <ExtendedContents>
    <SOPNode>
      <Slope>1.05 1.00 0.98</Slope>
      <Offset>0.01 0.00 -0.01</Offset>
      <Power>1.00 1.00 1.00</Power>
    </SOPNode>
    <SatNode><Saturation>1.10</Saturation></SatNode>
  </ExtendedContents>
</NonRealTimeMeta>"#;

        let cam = parse_sony_nrt_xml(xml).unwrap();
        assert_eq!(cam.make.as_deref(), Some("Sony"));
        assert_eq!(cam.model.as_deref(), Some("PXW-FX9"));
        assert_eq!(cam.capture_gamma.as_deref(), Some("SLog3"));
        assert_eq!(cam.exposure_index, Some(800));
        assert_eq!(cam.white_balance_k, Some(5600));
        assert_eq!(cam.start_timecode.as_deref(), Some("01:30:15:00"));
        assert!(cam.asc_cdl.is_some());
    }
}
