use crate::binary::{BinaryReader, IsoBox, parse_iso_boxes, scan_stream_boxes};
use crate::cbor::{CborValue, decode_cbor};
use crate::error::{MetadataError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_JUMBF_DEPTH: usize = 32;

/// ISO-BMFF `uuid` box user-type UUID for C2PA (`d8fec3d6-1b0e-483c-9297-5828877ec481`).
pub const BMFF_C2PA_UUID: [u8; 16] = [
    0xD8, 0xFE, 0xC3, 0xD6, 0x1B, 0x0E, 0x48, 0x3C, 0x92, 0x97, 0x58, 0x28, 0x87, 0x7E, 0xC4, 0x81,
];

/// Standard C2PA JUMBF UUID suffix (bytes 4..16): `0011-0010-8000-00AA00389B71`.
const C2PA_UUID_SUFFIX: [u8; 12] = [
    0x00, 0x11, 0x00, 0x10, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

#[derive(Debug, Clone)]
pub struct JumbfDescription {
    pub uuid: [u8; 16],
    pub toggles: u8,
    pub label: Option<String>,
    pub id: Option<u32>,
}

impl JumbfDescription {
    pub fn uuid_prefix(&self) -> Option<&str> {
        std::str::from_utf8(&self.uuid[0..4]).ok()
    }

    pub fn is_c2pa_prefix(&self, prefix: &[u8; 4]) -> bool {
        &self.uuid[0..4] == prefix && self.uuid[4..16] == C2PA_UUID_SUFFIX
    }
}

#[derive(Debug, Clone)]
pub struct JumbfBox<'a> {
    pub description: JumbfDescription,
    pub content_boxes: Vec<IsoBox<'a>>,
    pub children: Vec<JumbfBox<'a>>,
}

/// A parsed C2PA action from `c2pa.actions` or `c2pa.actions.v2`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paAction {
    pub action: String,
    pub software_agent: Option<String>,
    pub digital_source_type: Option<String>,
    pub when: Option<String>,
}

/// Parsed C2PA claim metadata (supports C2PA v1 and v2 CBOR claims).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paClaim {
    pub claim_generator: String,
    pub claim_generator_version: Option<String>,
    pub title: Option<String>,
    pub format: Option<String>,
    pub instance_id: Option<String>,
    pub algorithm: Option<String>,
    pub assertion_labels: Vec<String>,
}

/// Parsed C2PA COSE signature metadata (algorithm & certificate subject CN if embedded).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paSignatureInfo {
    pub algorithm: Option<String>,
    pub signer_name: Option<String>,
    pub cert_count: usize,
}

/// A single C2PA manifest inside a manifest store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paManifest {
    pub label: String,
    pub claim: C2paClaim,
    pub signature: C2paSignatureInfo,
    pub actions: Vec<C2paAction>,
    pub is_ai_generated: bool,
}

/// Parsed C2PA Content Credentials manifest store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paData {
    pub manifests: Vec<C2paManifest>,
    /// Indicates where the C2PA store was found (e.g. `"Embedded BMFF"`, `"JPEG APP11"`, `"PNG caBX"`, `"Sidecar .c2pa"`).
    pub source: String,
}

impl C2paData {
    pub fn active_manifest(&self) -> Option<&C2paManifest> {
        self.manifests.last()
    }

    pub fn summary_detail(&self) -> String {
        if let Some(m) = self.active_manifest() {
            let mut parts = Vec::new();
            if !m.claim.claim_generator.is_empty() {
                parts.push(m.claim.claim_generator.clone());
            }
            if let Some(signer) = &m.signature.signer_name {
                parts.push(format!("Signed by {signer}"));
            }
            if m.is_ai_generated {
                parts.push("AI Generated".to_string());
            }
            if parts.is_empty() {
                format!("{} manifest(s) ({})", self.manifests.len(), self.source)
            } else {
                parts.join(" · ")
            }
        } else {
            self.source.clone()
        }
    }
}

/// Parses a JUMBF `jumd` description box payload.
pub fn parse_jumbf_description(data: &[u8]) -> Result<JumbfDescription> {
    if data.len() < 17 {
        return Err(MetadataError::InvalidJumbf(
            "jumd description box smaller than 17 bytes".into(),
        ));
    }
    let mut reader = BinaryReader::new(data);
    let uuid = reader.read_array::<16>()?;
    let toggles = reader.read_u8()?;

    let label = if (toggles & 0x02) != 0 {
        Some(reader.read_c_string()?)
    } else {
        None
    };
    let id = if (toggles & 0x04) != 0 && reader.remaining() >= 4 {
        Some(reader.read_u32_be()?)
    } else {
        None
    };
    if (toggles & 0x08) != 0 && reader.remaining() >= 32 {
        reader.skip(32)?;
    }

    Ok(JumbfDescription {
        uuid,
        toggles,
        label,
        id,
    })
}

/// Parses a JUMBF superbox payload (the child boxes inside a `jumb` box).
pub fn parse_jumbf_superbox(data: &[u8]) -> Result<JumbfBox<'_>> {
    let boxes = parse_iso_boxes(data)?;
    parse_jumbf_superbox_from_boxes(&boxes, 0)
}

fn parse_jumbf_superbox_from_boxes<'a>(boxes: &[IsoBox<'a>], depth: usize) -> Result<JumbfBox<'a>> {
    if depth > MAX_JUMBF_DEPTH {
        return Err(MetadataError::DepthLimitExceeded(MAX_JUMBF_DEPTH));
    }
    let first = boxes
        .first()
        .filter(|b| &b.box_type == b"jumd")
        .ok_or_else(|| MetadataError::InvalidJumbf("Missing jumd description box".into()))?;
    let description = parse_jumbf_description(first.data)?;
    let mut content_boxes = Vec::new();
    let mut children = Vec::new();

    for b in boxes.iter().skip(1) {
        if &b.box_type == b"jumb" {
            if let Ok(sub_boxes) = parse_iso_boxes(b.data)
                && let Ok(child) = parse_jumbf_superbox_from_boxes(&sub_boxes, depth + 1)
            {
                children.push(child);
            }
        } else {
            content_boxes.push(b.clone());
        }
    }

    Ok(JumbfBox {
        description,
        content_boxes,
        children,
    })
}

/// Parses a C2PA manifest store from raw JUMBF bytes (starting with a `jumb` box header,
/// or directly with a `jumd` payload).
pub fn parse_c2pa_manifest_store(raw_jumbf: &[u8], source: &str) -> Result<C2paData> {
    let top_boxes = parse_iso_boxes(raw_jumbf)?;
    let store_box = if let Some(jumb) = top_boxes.iter().find(|b| &b.box_type == b"jumb") {
        parse_jumbf_superbox(jumb.data)?
    } else if top_boxes.first().is_some_and(|b| &b.box_type == b"jumd") {
        parse_jumbf_superbox_from_boxes(&top_boxes, 0)?
    } else {
        return Err(MetadataError::InvalidJumbf(
            "No top-level jumb/jumd box found".into(),
        ));
    };

    let mut manifests = Vec::new();
    if store_box.description.is_c2pa_prefix(b"c2ma")
        || store_box.description.is_c2pa_prefix(b"c2um")
    {
        if let Some(m) = parse_single_manifest(&store_box) {
            manifests.push(m);
        }
    } else {
        for child in &store_box.children {
            if (child.description.is_c2pa_prefix(b"c2ma")
                || child.description.is_c2pa_prefix(b"c2um")
                || child
                    .description
                    .label
                    .as_deref()
                    .is_some_and(|l| l.starts_with("urn:c2pa:") || l.starts_with("urn:uuid:")))
                && let Some(m) = parse_single_manifest(child)
            {
                manifests.push(m);
            }
        }
    }

    Ok(C2paData {
        manifests,
        source: source.to_string(),
    })
}

fn parse_single_manifest(manifest_box: &JumbfBox<'_>) -> Option<C2paManifest> {
    let label = manifest_box
        .description
        .label
        .clone()
        .unwrap_or_else(|| "urn:c2pa:manifest".to_string());

    let mut claim = C2paClaim::default();
    let mut signature = C2paSignatureInfo::default();
    let mut actions = Vec::new();
    let mut assertion_labels = Vec::new();

    for child in &manifest_box.children {
        let lbl = child.description.label.as_deref().unwrap_or("");
        if child.description.is_c2pa_prefix(b"c2cl")
            || child.description.is_c2pa_prefix(b"cacl")
            || lbl == "c2pa.claim"
            || lbl == "c2pa.claim.v2"
        {
            if let Some(cbor_box) = child.content_boxes.iter().find(|b| &b.box_type == b"cbor")
                && let Ok(val) = decode_cbor(cbor_box.data)
            {
                claim = parse_c2pa_claim(&val);
            }
        } else if child.description.is_c2pa_prefix(b"c2cs")
            || child.description.is_c2pa_prefix(b"casg")
            || lbl == "c2pa.signature"
        {
            if let Some(sig_box) = child.content_boxes.first()
                && let Ok(val) = decode_cbor(sig_box.data)
            {
                signature = parse_cose_signature(&val);
            }
        } else if child.description.is_c2pa_prefix(b"c2as")
            || child.description.is_c2pa_prefix(b"caas")
            || lbl == "c2pa.assertions"
        {
            for assertion in &child.children {
                if let Some(a_lbl) = assertion.description.label.clone() {
                    assertion_labels.push(a_lbl.clone());
                    if a_lbl.starts_with("c2pa.actions")
                        && let Some(cb) =
                            assertion.content_boxes.iter().find(|b| &b.box_type == b"cbor")
                        && let Ok(val) = decode_cbor(cb.data)
                    {
                        actions.extend(parse_c2pa_actions(&val));
                    }
                }
            }
        }
    }

    if claim.assertion_labels.is_empty() {
        claim.assertion_labels = assertion_labels;
    }

    let is_ai_generated = actions.iter().any(|a| {
        a.digital_source_type.as_deref().is_some_and(|dst| {
            let lower = dst.to_ascii_lowercase();
            lower.contains("trainedalgorithmicmedia")
                || lower.contains("algorithmicmedia")
                || lower.contains("compositewithtrainedalgorithmicmedia")
        })
    });

    Some(C2paManifest {
        label,
        claim,
        signature,
        actions,
        is_ai_generated,
    })
}

fn parse_c2pa_claim(val: &CborValue) -> C2paClaim {
    let mut claim = C2paClaim {
        title: val
            .get_str("dc:title")
            .and_then(CborValue::as_text)
            .map(str::to_string),
        format: val
            .get_str("dc:format")
            .and_then(CborValue::as_text)
            .map(str::to_string),
        instance_id: val
            .get_str("instanceID")
            .and_then(CborValue::as_text)
            .map(str::to_string),
        algorithm: val
            .get_str("alg")
            .and_then(CborValue::as_text)
            .map(str::to_string),
        ..Default::default()
    };

    // C2PA v1: `claim_generator` string
    if let Some(cg) = val.get_str("claim_generator").and_then(CborValue::as_text) {
        claim.claim_generator = cg.to_string();
    }
    // C2PA v2: `claim_generator_info` array or map with `name` & `version`
    if let Some(cgi) = val.get_str("claim_generator_info") {
        let info_obj = cgi
            .as_array()
            .and_then(|arr| arr.first())
            .unwrap_or(cgi);
        if let Some(name) = info_obj.get_str("name").and_then(CborValue::as_text) {
            if claim.claim_generator.is_empty() {
                claim.claim_generator = name.to_string();
            }
            claim.claim_generator_version = info_obj
                .get_str("version")
                .and_then(CborValue::as_text)
                .map(str::to_string);
        }
    }

    // Extract referenced assertion labels
    let refs = val
        .get_str("assertions")
        .or_else(|| val.get_str("created_assertions"))
        .and_then(CborValue::as_array);
    if let Some(arr) = refs {
        for item in arr {
            if let Some(url) = item.get_str("url").and_then(CborValue::as_text) {
                let short = url.rsplit('/').next().unwrap_or(url);
                claim.assertion_labels.push(short.to_string());
            }
        }
    }

    claim
}

fn parse_c2pa_actions(val: &CborValue) -> Vec<C2paAction> {
    let mut out = Vec::new();
    let Some(arr) = val.get_str("actions").and_then(CborValue::as_array) else {
        return out;
    };
    for item in arr {
        let Some(action) = item.get_str("action").and_then(CborValue::as_text) else {
            continue;
        };
        let software_agent = item.get_str("softwareAgent").and_then(|sa| {
            sa.as_text()
                .map(str::to_string)
                .or_else(|| sa.get_str("name").and_then(CborValue::as_text).map(str::to_string))
        });
        let digital_source_type = item
            .get_str("digitalSourceType")
            .and_then(CborValue::as_text)
            .map(str::to_string);
        let when = item
            .get_str("when")
            .and_then(CborValue::as_text)
            .map(str::to_string);
        out.push(C2paAction {
            action: action.to_string(),
            software_agent,
            digital_source_type,
            when,
        });
    }
    out
}

fn parse_cose_signature(val: &CborValue) -> C2paSignatureInfo {
    let mut info = C2paSignatureInfo::default();
    let Some(arr) = val.as_array() else {
        return info;
    };
    if arr.len() < 2 {
        return info;
    }

    // Protected header is a bstr-wrapped CBOR map (key 1 = alg, key 33 = x5chain)
    if let Some(prot_bytes) = arr[0].as_bytes()
        && let Ok(prot_map) = decode_cbor(prot_bytes)
    {
        if let Some(alg_val) = prot_map.get_int(1) {
            info.algorithm = cose_alg_name(alg_val).map(str::to_string);
        }
        extract_x5chain(&prot_map, &mut info);
    }

    // Unprotected header map may also hold key 33 (x5chain)
    if info.cert_count == 0 {
        extract_x5chain(&arr[1], &mut info);
    }

    info
}

fn cose_alg_name(v: &CborValue) -> Option<&'static str> {
    match v {
        CborValue::Negative(-7) => Some("ES256"),
        CborValue::Negative(-35) => Some("ES384"),
        CborValue::Negative(-36) => Some("ES512"),
        CborValue::Negative(-37) => Some("PS256"),
        CborValue::Negative(-38) => Some("PS384"),
        CborValue::Negative(-39) => Some("PS512"),
        CborValue::Negative(-8) => Some("EdDSA"),
        _ => None,
    }
}

fn extract_x5chain(map: &CborValue, info: &mut C2paSignatureInfo) {
    let Some(chain) = map.get_int(33) else {
        return;
    };
    if let Some(single_cert) = chain.as_bytes() {
        info.cert_count = 1;
        info.signer_name = extract_x509_subject_cn(single_cert);
    } else if let Some(certs) = chain.as_array() {
        info.cert_count = certs.len();
        if let Some(first_der) = certs.first().and_then(CborValue::as_bytes) {
            info.signer_name = extract_x509_subject_cn(first_der);
        }
    }
}

/// Lightweight DER scanner for X.509 Common Name (`2.5.4.3`, OID `55 04 03`) in the subject DN.
/// Takes the last CN occurrence in the certificate (which corresponds to the Subject rather than Issuer).
fn extract_x509_subject_cn(der: &[u8]) -> Option<String> {
    const CN_OID: [u8; 5] = [0x06, 0x03, 0x55, 0x04, 0x03];
    let mut last_cn = None;
    let mut i = 0usize;
    while i + 7 < der.len() {
        if der[i..i + 5] == CN_OID {
            let tag = der[i + 5];
            // UTF8String (0x0C), PrintableString (0x13), IA5String (0x16), TeletexString (0x14)
            if matches!(tag, 0x0C | 0x13 | 0x14 | 0x16) {
                let len_byte = der[i + 6];
                if len_byte < 0x80 {
                    let len = len_byte as usize;
                    let start = i + 7;
                    if start + len <= der.len() {
                        let s = String::from_utf8_lossy(&der[start..start + len])
                            .trim()
                            .to_string();
                        if !s.is_empty() {
                            last_cn = Some(s);
                        }
                    }
                }
            }
            i += 5;
        } else {
            i += 1;
        }
    }
    last_cn
}

/// Extracts and parses C2PA Content Credentials from any supported file (MP4/MOV/HEIF/AVIF,
/// JPEG APP11, PNG `caBX`, WebP/RIFF, `.c2pa` sidecar, or adjacent `<file>.c2pa` sidecar).
pub fn read_c2pa_from_path(path: &Path) -> Option<C2paData> {
    const MAX_C2PA_SIDECAR_BYTES: u64 = 64 * 1024 * 1024;
    // 1. Check direct `.c2pa` sidecar file
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("c2pa"))
        && std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_C2PA_SIDECAR_BYTES)
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(parsed) = parse_c2pa_manifest_store(&bytes, "Sidecar .c2pa")
        && !parsed.manifests.is_empty()
    {
        return Some(parsed);
    }

    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut head = [0u8; 32];
    let head_n = file.read(&mut head).ok()?;
    let head = &head[..head_n];

    // 2. ISO-BMFF (MP4 / MOV / M4V / HEIF / AVIF / CR3): stream-scan top-level `uuid` boxes
    if head.len() >= 12
        && (&head[4..8] == b"ftyp"
            || matches!(&head[4..8], b"wide" | b"mdat" | b"moov" | b"free" | b"skip"))
        && let Ok(boxes) = scan_stream_boxes(&mut file, 0, file_len)
    {
        for b in boxes {
            if b.uuid == Some(BMFF_C2PA_UUID)
                && b.payload_size <= 64 * 1024 * 1024
                && file.seek(SeekFrom::Start(b.payload_offset)).is_ok()
            {
                let mut payload = vec![0u8; b.payload_size as usize];
                if file.read_exact(&mut payload).is_ok() {
                    // BMFF C2PA uuid box starts with 4-byte fullbox version+flags (0) + purpose c-string + offset
                    let jumbf_slice = find_jumb_start(&payload).unwrap_or(&payload);
                    if let Ok(parsed) =
                        parse_c2pa_manifest_store(jumbf_slice, "Embedded ISO-BMFF")
                        && !parsed.manifests.is_empty()
                    {
                        return Some(parsed);
                    }
                }
            }
        }
    }

    // 3. JPEG: reassemble APP11 (0xFFEB) "JP" JUMBF segments (check all En streams)
    if head.len() >= 3
        && head[0] == 0xFF
        && head[1] == 0xD8
        && head[2] == 0xFF
        && file_len <= 128 * 1024 * 1024
        && let Ok(bytes) = std::fs::read(path)
    {
        for jumbf in extract_all_jumbf_from_jpeg(&bytes) {
            if let Ok(parsed) = parse_c2pa_manifest_store(&jumbf, "JPEG APP11")
                && !parsed.manifests.is_empty()
            {
                return Some(parsed);
            }
        }
    }

    // 4. PNG: extract `caBX` chunk
    if head.starts_with(b"\x89PNG\r\n\x1a\n")
        && let Some(jumbf) = extract_png_chunk(&mut file, file_len, b"caBX")
        && let Ok(parsed) = parse_c2pa_manifest_store(&jumbf, "PNG caBX")
        && !parsed.manifests.is_empty()
    {
        return Some(parsed);
    }

    // 5. RIFF (WebP / WAV / AVI): extract `C2PA` or `JUMB` chunk
    if head.len() >= 12
        && &head[0..4] == b"RIFF"
        && let Some(jumbf) = extract_riff_chunk(&mut file, file_len, &[b"C2PA", b"JUMB"])
        && let Ok(parsed) = parse_c2pa_manifest_store(&jumbf, "RIFF C2PA")
        && !parsed.manifests.is_empty()
    {
        return Some(parsed);
    }

    // 6. External sidecar `<filename>.c2pa` or `<stem>.c2pa`
    let mut append_os = path.as_os_str().to_os_string();
    append_os.push(".c2pa");
    let sidecar_append = std::path::PathBuf::from(append_os);
    let sidecar_replace = path.with_extension("c2pa");
    for candidate in [sidecar_append, sidecar_replace] {
        if candidate != path
            && candidate.is_file()
            && std::fs::metadata(&candidate).is_ok_and(|m| m.len() <= MAX_C2PA_SIDECAR_BYTES)
            && let Ok(bytes) = std::fs::read(&candidate)
            && let Ok(parsed) = parse_c2pa_manifest_store(&bytes, "Sidecar .c2pa")
            && !parsed.manifests.is_empty()
        {
            return Some(parsed);
        }
    }

    None
}

fn find_jumb_start(data: &[u8]) -> Option<&[u8]> {
    for i in 0..data.len().saturating_sub(8) {
        if &data[i + 4..i + 8] == b"jumb" {
            return Some(&data[i..]);
        }
    }
    None
}

/// Reassembles the first JPEG APP11 (`0xFFEB`) JUMBF stream containing a `"jumb"` box.
pub fn extract_jumbf_from_jpeg(data: &[u8]) -> Option<Vec<u8>> {
    extract_all_jumbf_from_jpeg(data).into_iter().next()
}

/// Reassembles all JPEG APP11 (`0xFFEB`) JUMBF streams keyed by Box Instance Number (`En`).
pub fn extract_all_jumbf_from_jpeg(data: &[u8]) -> Vec<Vec<u8>> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Vec::new();
    }
    let mut pos = 2usize;
    let mut streams: BTreeMap<u16, Vec<(u32, Vec<u8>)>> = BTreeMap::new();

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
            break; // SOS or EOI
        }
        if pos + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            break;
        }
        let payload = &data[pos + 2..pos + seg_len];
        pos += seg_len;

        // APP11 = 0xEB; JUMBF header: "JP" (2) + En (2) + Z (4) + LBox (4) + TBox (4) [+ XLBox (8) if LBox == 1]
        if marker == 0xEB && payload.len() >= 16 && &payload[0..2] == b"JP" {
            let en = u16::from_be_bytes([payload[2], payload[3]]);
            let z = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let chunk = if z == 1 {
                payload[8..].to_vec()
            } else if payload[8..12] == [0, 0, 0, 1] {
                // ISO/IEC 19566-5: LBox == 1 repeats LBox (4) + TBox (4) + XLBox (8) = 16 bytes
                if payload.len() >= 24 {
                    payload[24..].to_vec()
                } else {
                    Vec::new()
                }
            } else {
                // Continuation packets repeat LBox+TBox (8 bytes) before continuing payload
                payload[16..].to_vec()
            };
            streams.entry(en).or_default().push((z, chunk));
        }
    }

    let mut out = Vec::new();
    for (_, mut parts) in streams {
        parts.sort_by_key(|(z, _)| *z);
        let assembled: Vec<u8> = parts.into_iter().flat_map(|(_, b)| b).collect();
        if find_jumb_start(&assembled).is_some() {
            out.push(assembled);
        }
    }
    out
}

pub(crate) fn extract_png_chunk(
    file: &mut File,
    file_len: u64,
    target_type: &[u8; 4],
) -> Option<Vec<u8>> {
    extract_png_chunk_matching(file, file_len, target_type, |_| true)
}

pub(crate) fn extract_png_chunk_matching<F>(
    file: &mut File,
    file_len: u64,
    target_type: &[u8; 4],
    mut predicate: F,
) -> Option<Vec<u8>>
where
    F: FnMut(&[u8]) -> bool,
{
    const MAX_PNG_CHUNKS: usize = 16_384;
    let mut pos = 8u64;
    let mut chunks_seen = 0usize;
    while pos + 12 <= file_len && chunks_seen < MAX_PNG_CHUNKS {
        chunks_seen += 1;
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let chunk_type = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let payload_end = pos.checked_add(8).and_then(|s| s.checked_add(len));
        if &chunk_type == target_type
            && len <= 64 * 1024 * 1024
            && payload_end.is_some_and(|end| end <= file_len)
        {
            let mut buf = vec![0u8; len as usize];
            file.read_exact(&mut buf).ok()?;
            if predicate(&buf) {
                return Some(buf);
            }
        }
        if &chunk_type == b"IEND" {
            break;
        }
        pos = pos.checked_add(12 + len)?;
    }
    None
}

pub(crate) fn extract_riff_chunk(
    file: &mut File,
    file_len: u64,
    targets: &[&[u8; 4]],
) -> Option<Vec<u8>> {
    const MAX_RIFF_CHUNKS: usize = 16_384;
    let mut pos = 12u64;
    let mut chunks_seen = 0usize;
    while pos + 8 <= file_len && chunks_seen < MAX_RIFF_CHUNKS {
        chunks_seen += 1;
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;
        let fourcc = [hdr[0], hdr[1], hdr[2], hdr[3]];
        let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        let payload_end = pos.checked_add(8).and_then(|s| s.checked_add(len));
        if targets.iter().any(|t| **t == fourcc)
            && len <= 64 * 1024 * 1024
            && payload_end.is_some_and(|end| end <= file_len)
        {
            let mut buf = vec![0u8; len as usize];
            file.read_exact(&mut buf).ok()?;
            return Some(buf);
        }
        let padded = len + (len & 1);
        pos = pos.checked_add(8 + padded)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::BinaryWriter;

    fn make_jumd(prefix: &[u8; 4], label: &str) -> Vec<u8> {
        let mut w = BinaryWriter::new();
        let mut uuid = [0u8; 16];
        uuid[0..4].copy_from_slice(prefix);
        uuid[4..16].copy_from_slice(&C2PA_UUID_SUFFIX);
        w.write_bytes(&uuid);
        w.write_u8(0x03); // requestable + label
        w.write_bytes(label.as_bytes());
        w.write_u8(0);
        w.into_vec()
    }

    fn make_jumb(prefix: &[u8; 4], label: &str, body: &[u8]) -> Vec<u8> {
        let mut inner = BinaryWriter::new();
        let jumd = make_jumd(prefix, label);
        inner.write_iso_box(b"jumd", &jumd);
        inner.write_bytes(body);
        let mut outer = BinaryWriter::new();
        outer.write_iso_box(b"jumb", inner.as_slice());
        outer.into_vec()
    }

    #[test]
    fn parses_synthetic_c2pa_jumbf_manifest_store() {
        // CBOR claim map: { "claim_generator": "Aagedal/5.0", "dc:title": "Master.mov" }
        let mut claim_cbor = Vec::new();
        claim_cbor.push(0xA2); // map(2)
        claim_cbor.push(0x6F); // text(15)
        claim_cbor.extend_from_slice(b"claim_generator");
        claim_cbor.push(0x6B); // text(11)
        claim_cbor.extend_from_slice(b"Aagedal/5.0");
        claim_cbor.push(0x68); // text(8)
        claim_cbor.extend_from_slice(b"dc:title");
        claim_cbor.push(0x6A); // text(10)
        claim_cbor.extend_from_slice(b"Master.mov");

        let mut claim_content = BinaryWriter::new();
        claim_content.write_iso_box(b"cbor", &claim_cbor);
        let claim_box = make_jumb(b"c2cl", "c2pa.claim", claim_content.as_slice());

        let manifest_box = make_jumb(b"c2ma", "urn:c2pa:1234", &claim_box);
        let store = make_jumb(b"c2pa", "c2pa", &manifest_box);

        let parsed = parse_c2pa_manifest_store(&store, "Test").unwrap();
        assert_eq!(parsed.manifests.len(), 1);
        let active = parsed.active_manifest().unwrap();
        assert_eq!(active.label, "urn:c2pa:1234");
        assert_eq!(active.claim.claim_generator, "Aagedal/5.0");
        assert_eq!(active.claim.title.as_deref(), Some("Master.mov"));
    }
}
