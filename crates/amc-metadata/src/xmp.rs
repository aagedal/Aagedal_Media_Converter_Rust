use crate::error::{MetadataError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// ISO-BMFF XMP `uuid` box UUID (`be7acfcb-97a9-42e8-9c71-999491e3afac`).
pub const BMFF_XMP_UUID: [u8; 16] = [
    0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC,
];

/// Parsed XMP (Adobe Extensible Metadata Platform) packet data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct XmpData {
    pub title: Option<String>,
    pub description: Option<String>,
    pub creators: Vec<String>,
    pub rights: Option<String>,
    pub keywords: Vec<String>,
    pub rating: Option<i32>,
    pub label: Option<String>,
    pub create_date: Option<String>,
    pub modify_date: Option<String>,
    pub creator_tool: Option<String>,
    pub digital_source_type: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    /// `xmpDM:startTimecode` time value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_timecode: Option<String>,
    /// `xmpDM:altTimecode` time value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_timecode: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

impl XmpData {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.description.is_none()
            && self.creators.is_empty()
            && self.rights.is_none()
            && self.keywords.is_empty()
            && self.rating.is_none()
            && self.label.is_none()
            && self.create_date.is_none()
            && self.modify_date.is_none()
            && self.creator_tool.is_none()
            && self.digital_source_type.is_none()
            && self.make.is_none()
            && self.model.is_none()
            && self.lens.is_none()
            && self.gps_latitude.is_none()
            && self.gps_longitude.is_none()
            && self.start_timecode.is_none()
            && self.alt_timecode.is_none()
            && self.extra.is_empty()
    }

    /// Serializes this `XmpData` to a standards-compliant RDF/XMP XML packet compatible with
    /// Adobe Bridge, Photo Mechanic, Lightroom, and ExifTool.
    pub fn to_xml(&self) -> String {
        let mut out = String::from(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
             <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
             <rdf:Description rdf:about=\"\"\n\
               xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
               xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n\
               xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n\
               xmlns:iptcExt=\"http://iptc.org/std/Iptc4xmpExt/2008-02-29/\"\n\
               xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\"\n\
               xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n\
               xmlns:aux=\"http://ns.adobe.com/exif/1.0/aux/\">\n",
        );

        if let Some(t) = &self.title {
            out.push_str(&format!(
                "  <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n",
                xml_escape(t)
            ));
        }
        if let Some(d) = &self.description {
            out.push_str(&format!(
                "  <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>\n",
                xml_escape(d)
            ));
        }
        if let Some(r) = &self.rights {
            out.push_str(&format!(
                "  <dc:rights><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:rights>\n",
                xml_escape(r)
            ));
        }
        if !self.creators.is_empty() {
            out.push_str("  <dc:creator><rdf:Seq>\n");
            for c in &self.creators {
                out.push_str(&format!("    <rdf:li>{}</rdf:li>\n", xml_escape(c)));
            }
            out.push_str("  </rdf:Seq></dc:creator>\n");
        }
        if !self.keywords.is_empty() {
            out.push_str("  <dc:subject><rdf:Bag>\n");
            for k in &self.keywords {
                out.push_str(&format!("    <rdf:li>{}</rdf:li>\n", xml_escape(k)));
            }
            out.push_str("  </rdf:Bag></dc:subject>\n");
        }
        if let Some(rating) = self.rating {
            out.push_str(&format!("  <xmp:Rating>{rating}</xmp:Rating>\n"));
        }
        if let Some(label) = &self.label {
            out.push_str(&format!("  <xmp:Label>{}</xmp:Label>\n", xml_escape(label)));
        }
        if let Some(dt) = &self.create_date {
            out.push_str(&format!(
                "  <xmp:CreateDate>{}</xmp:CreateDate>\n",
                xml_escape(dt)
            ));
        }
        if let Some(dt) = &self.modify_date {
            out.push_str(&format!(
                "  <xmp:ModifyDate>{}</xmp:ModifyDate>\n",
                xml_escape(dt)
            ));
        }
        if let Some(tool) = &self.creator_tool {
            out.push_str(&format!(
                "  <xmp:CreatorTool>{}</xmp:CreatorTool>\n",
                xml_escape(tool)
            ));
        }
        if let Some(dst) = &self.digital_source_type {
            out.push_str(&format!(
                "  <iptcExt:DigitalSourceType>{}</iptcExt:DigitalSourceType>\n",
                xml_escape(dst)
            ));
        }
        if let Some(make) = &self.make {
            out.push_str(&format!("  <tiff:Make>{}</tiff:Make>\n", xml_escape(make)));
        }
        if let Some(model) = &self.model {
            out.push_str(&format!(
                "  <tiff:Model>{}</tiff:Model>\n",
                xml_escape(model)
            ));
        }
        if let Some(lens) = &self.lens {
            out.push_str(&format!("  <aux:Lens>{}</aux:Lens>\n", xml_escape(lens)));
        }
        if let Some(lat) = self.gps_latitude {
            out.push_str(&format!(
                "  <exif:GPSLatitude>{}</exif:GPSLatitude>\n",
                format_xmp_gps(lat, 'N', 'S')
            ));
        }
        if let Some(lon) = self.gps_longitude {
            out.push_str(&format!(
                "  <exif:GPSLongitude>{}</exif:GPSLongitude>\n",
                format_xmp_gps(lon, 'E', 'W')
            ));
        }
        for (k, v) in &self.extra {
            if matches!(
                k.as_str(),
                "photoshop:Credit"
                    | "photoshop:Source"
                    | "photoshop:Headline"
                    | "photoshop:City"
                    | "photoshop:Country"
            ) {
                out.push_str(&format!("  <{k}>{}</{k}>\n", xml_escape(v)));
            }
        }

        out.push_str("</rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n");
        out
    }
}

/// Parses an XMP XML packet (bytes or UTF-8 string) into `XmpData`.
pub fn parse_xmp(raw: &str) -> Result<XmpData> {
    if !raw.contains("rdf:RDF") && !raw.contains("xmpmeta") && !raw.contains("rdf:Description") {
        return Err(MetadataError::InvalidXmp(
            "Input does not contain an XMP RDF packet".into(),
        ));
    }

    let mut data = XmpData::default();

    // Parse attribute-form properties across ALL `<rdf:Description ...>` elements
    for desc_attrs in extract_all_tag_attributes(raw, "rdf:Description") {
        for (k, v) in desc_attrs {
            let val = xml_unescape(&v);
            match k.as_str() {
                "xmp:Rating" => data.rating = val.parse().ok(),
                "xmp:Label" => data.label = Some(val),
                "xmp:CreateDate" => data.create_date = Some(val),
                "xmp:ModifyDate" => data.modify_date = Some(val),
                "xmp:CreatorTool" => data.creator_tool = Some(val),
                "iptcExt:DigitalSourceType" => data.digital_source_type = Some(val),
                "tiff:Make" => data.make = Some(val),
                "tiff:Model" => data.model = Some(val),
                "aux:Lens" => data.lens = Some(val),
                "exif:GPSLatitude" => data.gps_latitude = parse_xmp_gps(&val),
                "exif:GPSLongitude" => data.gps_longitude = parse_xmp_gps(&val),
                "photoshop:Credit" | "photoshop:Source" | "photoshop:Headline"
                | "photoshop:City" | "photoshop:Country" => {
                    data.extra.insert(k, val);
                }
                _ => {}
            }
        }
    }

    // Parse element-form properties (including `<rdf:Alt>`/`<rdf:Bag>`/`<rdf:Seq>` containers)
    if let Some(block) = extract_element_inner(raw, "dc:title") {
        data.title = first_rdf_li(&block).or_else(|| non_empty_text(&block));
    }
    if let Some(block) = extract_element_inner(raw, "dc:description") {
        data.description = first_rdf_li(&block).or_else(|| non_empty_text(&block));
    }
    if let Some(block) = extract_element_inner(raw, "dc:rights") {
        data.rights = first_rdf_li(&block).or_else(|| non_empty_text(&block));
    }
    if let Some(block) = extract_element_inner(raw, "dc:creator") {
        data.creators = all_rdf_li(&block);
    }
    if let Some(block) = extract_element_inner(raw, "dc:subject") {
        data.keywords = all_rdf_li(&block);
    }

    if data.rating.is_none()
        && let Some(v) = extract_element_text(raw, "xmp:Rating")
    {
        data.rating = v.parse().ok();
    }
    if data.label.is_none() {
        data.label = extract_element_text(raw, "xmp:Label");
    }
    if data.create_date.is_none() {
        data.create_date = extract_element_text(raw, "xmp:CreateDate");
    }
    if data.modify_date.is_none() {
        data.modify_date = extract_element_text(raw, "xmp:ModifyDate");
    }
    if data.creator_tool.is_none() {
        data.creator_tool = extract_element_text(raw, "xmp:CreatorTool");
    }
    if data.digital_source_type.is_none() {
        data.digital_source_type = extract_element_text(raw, "iptcExt:DigitalSourceType");
    }
    if data.make.is_none() {
        data.make = extract_element_text(raw, "tiff:Make");
    }
    if data.model.is_none() {
        data.model = extract_element_text(raw, "tiff:Model");
    }
    if data.lens.is_none() {
        data.lens = extract_element_text(raw, "aux:Lens");
    }
    if data.gps_latitude.is_none()
        && let Some(v) = extract_element_text(raw, "exif:GPSLatitude")
    {
        data.gps_latitude = parse_xmp_gps(&v);
    }
    if data.gps_longitude.is_none()
        && let Some(v) = extract_element_text(raw, "exif:GPSLongitude")
    {
        data.gps_longitude = parse_xmp_gps(&v);
    }
    for tag in [
        "photoshop:Credit",
        "photoshop:Source",
        "photoshop:Headline",
        "photoshop:City",
        "photoshop:Country",
    ] {
        if !data.extra.contains_key(tag)
            && let Some(v) = extract_element_text(raw, tag)
        {
            data.extra.insert(tag.to_string(), v);
        }
    }

    data.start_timecode = xmp_time_value(raw, "xmpDM:startTimecode");
    data.alt_timecode = xmp_time_value(raw, "xmpDM:altTimecode");

    Ok(data)
}

/// The `xmpDM:timeValue` of a Timecode struct, in attribute form
/// (`<xmpDM:startTimecode xmpDM:timeValue="01:00:00:00"/>`) or element form.
fn xmp_time_value(raw: &str, tag: &str) -> Option<String> {
    let attr = extract_all_tag_attributes(raw, tag).into_iter().find_map(|attrs| {
        attrs
            .into_iter()
            .find(|(k, _)| k == "xmpDM:timeValue")
            .map(|(_, v)| xml_unescape(&v))
    });
    attr.or_else(|| {
        let inner = extract_element_inner(raw, tag)?;
        extract_element_text(&inner, "xmpDM:timeValue").or_else(|| {
            extract_all_tag_attributes(&inner, "rdf:Description")
                .into_iter()
                .flatten()
                .find(|(k, _)| k == "xmpDM:timeValue")
                .map(|(_, v)| xml_unescape(&v))
        })
    })
    .map(|v| v.trim().to_string())
    .filter(|v| !v.is_empty())
}

/// Reads an adjacent `.xmp` sidecar if present (`<stem>.xmp`, `<stem>.XMP`, `<file>.xmp`, or `<file>.XMP`).
pub fn read_xmp_sidecar_for(path: &Path) -> Option<XmpData> {
    let mut appended_lower = path.as_os_str().to_os_string();
    appended_lower.push(".xmp");
    let mut appended_upper = path.as_os_str().to_os_string();
    appended_upper.push(".XMP");
    let candidates = [
        path.with_extension("xmp"),
        path.with_extension("XMP"),
        std::path::PathBuf::from(appended_lower),
        std::path::PathBuf::from(appended_upper),
    ];
    for c in candidates {
        if c != path
            && c.is_file()
            && let Some(raw) = crate::read_bounded_utf8_sidecar(&c, 16 * 1024 * 1024)
            && let Ok(parsed) = parse_xmp(&raw)
            && !parsed.is_empty()
        {
            return Some(parsed);
        }
    }
    None
}

/// Extracts embedded XMP from JPEG `APP1` (`http://ns.adobe.com/xap/1.0/\0`).
pub fn extract_xmp_from_jpeg(data: &[u8]) -> Option<XmpData> {
    const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            break;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if pos + 2 > data.len() {
            break;
        }
        let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if len < 2 || pos + len > data.len() {
            break;
        }
        let payload = &data[pos + 2..pos + len];
        pos += len;
        if marker == 0xE1 && payload.starts_with(XMP_HEADER) {
            let xml = String::from_utf8_lossy(&payload[XMP_HEADER.len()..]);
            if let Ok(parsed) = parse_xmp(&xml) {
                return Some(parsed);
            }
        }
    }
    None
}

/// Parses XMP GPS coordinates (`"59,54.83N"` or `"59,54,49.8N"` or decimal `"59.9138"`).
pub fn parse_xmp_gps(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (body, hem_sign) = match trimmed.chars().last()? {
        'N' | 'n' | 'E' | 'e' => (&trimmed[..trimmed.len() - 1], Some(1.0)),
        'S' | 's' | 'W' | 'w' => (&trimmed[..trimmed.len() - 1], Some(-1.0)),
        _ => (trimmed, None),
    };
    let parts: Vec<f64> = body
        .split(',')
        .filter_map(|p| p.trim().parse::<f64>().ok())
        .collect();
    let deg = match parts.as_slice() {
        [d] => d.abs(),
        [d, m] => d.abs() + m / 60.0,
        [d, m, s] => d.abs() + m / 60.0 + s / 3600.0,
        _ => return None,
    };
    let sign = hem_sign.unwrap_or_else(|| if parts[0].is_sign_negative() { -1.0 } else { 1.0 });
    let signed = deg * sign;
    signed.is_finite().then_some(signed)
}

fn format_xmp_gps(val: f64, pos_hem: char, neg_hem: char) -> String {
    let hem = if val < 0.0 { neg_hem } else { pos_hem };
    let abs = val.abs();
    let deg = abs.floor() as u32;
    let mins = (abs - deg as f64) * 60.0;
    format!("{deg},{mins:.5}{hem}")
}

fn find_open_tag(xml: &str, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut search_from = 0usize;
    while let Some(rel) = xml[search_from..].find(&open) {
        let idx = search_from + rel;
        let after = idx + open.len();
        if let Some(&next) = xml.as_bytes().get(after)
            && (next.is_ascii_whitespace() || next == b'>' || next == b'/')
        {
            return Some(idx);
        }
        search_from = after;
    }
    None
}

fn extract_element_inner(xml: &str, tag: &str) -> Option<String> {
    let open_len = tag.len() + 1;
    let close = format!("</{tag}>");
    let mut search_from = 0usize;
    while let Some(rel) = find_open_tag(&xml[search_from..], tag) {
        let start_idx = search_from + rel;
        let after_open = &xml[start_idx + open_len..];
        let gt = after_open.find('>')?;
        if gt > 0 && after_open.as_bytes()[gt - 1] == b'/' {
            search_from = start_idx + open_len + gt + 1;
            continue; // skip self-closing and keep searching
        }
        let body_start = start_idx + open_len + gt + 1;
        let rel_end = xml[body_start..].find(&close)?;
        return Some(xml[body_start..body_start + rel_end].to_string());
    }
    None
}

fn extract_element_text(xml: &str, tag: &str) -> Option<String> {
    let inner = extract_element_inner(xml, tag)?;
    non_empty_text(&inner)
}

fn non_empty_text(raw: &str) -> Option<String> {
    let trimmed_raw = raw.trim();
    if trimmed_raw.is_empty() || trimmed_raw.contains('<') {
        return None;
    }
    let clean = xml_unescape(trimmed_raw);
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

fn first_rdf_li(block: &str) -> Option<String> {
    let mut fallback = None;
    let mut rest = block;
    while let Some(pos) = rest.find("<rdf:li") {
        let after = &rest[pos + "<rdf:li".len()..];
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        if gt > 0 && after.as_bytes()[gt - 1] == b'/' {
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</rdf:li>") else {
            break;
        };
        let text = xml_unescape(body[..end].trim());
        if !text.is_empty() {
            if attrs.contains("x-default") {
                return Some(text);
            }
            if fallback.is_none() {
                fallback = Some(text);
            }
        }
        rest = &body[end + "</rdf:li>".len()..];
    }
    fallback
}

fn all_rdf_li(block: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = block;
    while let Some(pos) = rest.find("<rdf:li") {
        let after = &rest[pos + "<rdf:li".len()..];
        let Some(gt) = after.find('>') else { break };
        if gt > 0 && after.as_bytes()[gt - 1] == b'/' {
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let Some(end) = body.find("</rdf:li>") else {
            break;
        };
        let text = xml_unescape(body[..end].trim());
        if !text.is_empty() {
            items.push(text);
        }
        rest = &body[end + "</rdf:li>".len()..];
    }
    items
}

pub(crate) fn extract_all_tag_attributes(xml: &str, tag: &str) -> Vec<Vec<(String, String)>> {
    let open_len = tag.len() + 1;
    let mut results = Vec::new();
    let mut rest = xml;
    while let Some(start) = find_open_tag(rest, tag) {
        let after = &rest[start + open_len..];
        let Some(gt) = after.find('>') else { break };
        results.push(parse_xml_attributes(&after[..gt]));
        rest = &after[gt + 1..];
    }
    results
}

pub(crate) fn parse_xml_attributes(raw: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = &raw[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let val = &raw[val_start..i];
        if i < bytes.len() {
            i += 1;
        }
        if !key.is_empty() {
            attrs.push((key.to_string(), val.to_string()));
        }
    }
    attrs
}

pub(crate) fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) fn xml_unescape(raw: &str) -> String {
    raw.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_xmp_xml_and_gps() {
        let xmp = XmpData {
            title: Some("Oslo Master & Cut".into()),
            description: Some("Broadcast master".into()),
            creators: vec!["Truls Aagedal".into()],
            keywords: vec!["broadcast".into(), "hdr".into()],
            rating: Some(5),
            make: Some("Sony".into()),
            model: Some("FX9".into()),
            gps_latitude: Some(59.91386),
            gps_longitude: Some(10.75224),
            ..Default::default()
        };
        let xml = xmp.to_xml();
        let parsed = parse_xmp(&xml).unwrap();
        assert_eq!(parsed.title.as_deref(), Some("Oslo Master & Cut"));
        assert_eq!(parsed.creators, vec!["Truls Aagedal"]);
        assert_eq!(parsed.keywords, vec!["broadcast", "hdr"]);
        assert_eq!(parsed.rating, Some(5));
        assert_eq!(parsed.make.as_deref(), Some("Sony"));
        assert_eq!(parsed.model.as_deref(), Some("FX9"));
        assert!((parsed.gps_latitude.unwrap() - 59.91386).abs() < 1e-4);
        assert!((parsed.gps_longitude.unwrap() - 10.75224).abs() < 1e-4);
    }

    #[test]
    fn parses_escaped_angle_brackets_multiple_descriptions_and_round_trips_extra() {
        let raw = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description rdf:about="" xmp:Rating="4">
                    <dc:description>A &lt; B &amp; C</dc:description>
                </rdf:Description>
                <rdf:Description rdf:about="" tiff:Make="ARRI" tiff:Model="ALEXA 35" photoshop:City="Oslo"/>
            </rdf:RDF>
        </x:xmpmeta>"#;
        let parsed = parse_xmp(raw).unwrap();
        assert_eq!(parsed.rating, Some(4));
        assert_eq!(parsed.description.as_deref(), Some("A < B & C"));
        assert_eq!(parsed.make.as_deref(), Some("ARRI"));
        assert_eq!(parsed.model.as_deref(), Some("ALEXA 35"));
        assert_eq!(parsed.extra.get("photoshop:City").map(String::as_str), Some("Oslo"));

        // Verify extra photoshop:* tags round-trip through to_xml()
        let xml = parsed.to_xml();
        let reparsed = parse_xmp(&xml).unwrap();
        assert_eq!(reparsed.extra.get("photoshop:City").map(String::as_str), Some("Oslo"));
    }

    #[test]
    fn exact_tag_boundary_prevents_prefix_collisions() {
        let raw = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description rdf:about="">
                    <xmp:RatingExtra>99</xmp:RatingExtra>
                    <xmp:Rating>3</xmp:Rating>
                </rdf:Description>
            </rdf:RDF>
        </x:xmpmeta>"#;
        let parsed = parse_xmp(raw).unwrap();
        assert_eq!(parsed.rating, Some(3));

        // Self-closing <rdf:li/> must not swallow the following <rdf:li> element
        let bag = "<rdf:Bag><rdf:li/><rdf:li>alpha</rdf:li><rdf:li>beta</rdf:li></rdf:Bag>";
        assert_eq!(all_rdf_li(bag), vec!["alpha".to_string(), "beta".to_string()]);

        // Signed negative DMS without hemisphere letter preserves minus sign
        let lat = parse_xmp_gps("-59,54.83").unwrap();
        assert!((lat - -59.9138333).abs() < 1e-4, "expected negative lat, got {lat}");
    }

    #[test]
    fn parses_xmp_dm_start_and_alternate_timecodes() {
        let attr = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description rdf:about="">
            <xmpDM:startTimecode xmpDM:timeFormat="25Timecode" xmpDM:timeValue="10:00:00:00"/>
            <xmpDM:altTimecode rdf:parseType="Resource">
              <xmpDM:timeValue>10:00:01:12</xmpDM:timeValue>
              <xmpDM:timeFormat>25Timecode</xmpDM:timeFormat>
            </xmpDM:altTimecode>
        </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let x = parse_xmp(attr).unwrap();
        assert_eq!(x.start_timecode.as_deref(), Some("10:00:00:00"));
        assert_eq!(x.alt_timecode.as_deref(), Some("10:00:01:12"));

        let nested = r#"<rdf:RDF><rdf:Description rdf:about=""><xmpDM:startTimecode>
            <rdf:Description xmpDM:timeValue="01:02:03;04" xmpDM:timeFormat="2997DropTimecode"/>
        </xmpDM:startTimecode></rdf:Description></rdf:RDF>"#;
        let x = parse_xmp(nested).unwrap();
        assert_eq!(x.start_timecode.as_deref(), Some("01:02:03;04"));
        assert_eq!(x.alt_timecode, None);
    }
}
