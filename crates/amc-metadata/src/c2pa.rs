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
    /// What was done, in the writer's words (`description`, or v1 `parameters.description`).
    #[serde(default)]
    pub description: Option<String>,
}

/// An asset this one was made from (`c2pa.ingredient`, any version).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paIngredient {
    pub title: Option<String>,
    pub format: Option<String>,
    /// `parentOf`, `componentOf` or `inputTo`.
    pub relationship: Option<String>,
}

/// One `c2pa.training-mining` / `cawg.training-mining` entry, e.g. generative AI training
/// not allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paTrainingPermission {
    /// e.g. `c2pa.ai_generative_training`.
    pub category: String,
    /// `allowed`, `notAllowed` or `constrained`.
    #[serde(rename = "use")]
    pub usage: String,
    pub constraint_info: Option<String>,
}

/// A preview image signed into a manifest (`c2pa.thumbnail.claim.*` or
/// `c2pa.thumbnail.ingredient.*`): what the signer saw.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct C2paThumbnail {
    pub media_type: Option<String>,
    pub data: Vec<u8>,
}

/// Parsed C2PA claim metadata (supports C2PA v1 and v2 CBOR claims).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paClaim {
    /// The v1 `claim_generator` string, else the v2 `claim_generator_info` name.
    pub claim_generator: String,
    pub claim_generator_version: Option<String>,
    /// `claim_generator_info.name`, when the claim has one.
    #[serde(default)]
    pub claim_generator_info_name: Option<String>,
    pub title: Option<String>,
    pub format: Option<String>,
    pub instance_id: Option<String>,
    pub algorithm: Option<String>,
    pub assertion_labels: Vec<String>,
    /// Number of assertions from earlier manifests this claim redacts.
    #[serde(default)]
    pub redacted_assertion_count: usize,
}

/// Parsed C2PA COSE signature metadata, read from the envelope and its leaf certificate.
/// This describes who signed; nothing here verifies the signature or checks the signer
/// against a trust list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paSignatureInfo {
    pub algorithm: Option<String>,
    /// Leaf certificate subject common name.
    pub signer_name: Option<String>,
    pub cert_count: usize,
    /// True when the COSE envelope carries signature bytes.
    #[serde(default)]
    pub signed: bool,
    /// Leaf certificate subject organization.
    #[serde(default)]
    pub signer_organization: Option<String>,
    /// Leaf certificate issuer organization, else its common name.
    #[serde(default)]
    pub issuer: Option<String>,
    /// Leaf certificate `notAfter`, in seconds since 1970 (UTC).
    #[serde(default)]
    pub certificate_expiry: Option<i64>,
    /// Signing time from the RFC 3161 time-stamp token, in seconds since 1970 (UTC).
    #[serde(default)]
    pub timestamp: Option<i64>,
    /// True when the signature carries a time-stamp token, readable or not.
    #[serde(default)]
    pub has_timestamp: bool,
}

impl C2paSignatureInfo {
    /// "Name (Organization)", or whichever of the two the certificate has.
    pub fn signer_description(&self) -> Option<String> {
        match (&self.signer_name, &self.signer_organization) {
            (Some(name), Some(org)) if name != org => Some(format!("{name} ({org})")),
            (Some(name), _) => Some(name.clone()),
            (None, Some(org)) => Some(org.clone()),
            (None, None) => None,
        }
    }
}

/// A single C2PA manifest inside a manifest store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct C2paManifest {
    pub label: String,
    pub claim: C2paClaim,
    pub signature: C2paSignatureInfo,
    pub actions: Vec<C2paAction>,
    /// Some action declares a generative-AI digital source type.
    pub is_ai_generated: bool,
    #[serde(default)]
    pub ingredients: Vec<C2paIngredient>,
    /// From `stds.schema-org.CreativeWork` or IPTC assertions, without duplicates.
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub copyright: Option<String>,
    #[serde(default)]
    pub training_mining: Vec<C2paTrainingPermission>,
    /// A CAWG identity assertion links the credential to a named person or organisation.
    #[serde(default)]
    pub has_identity_assertion: bool,
    #[serde(skip)]
    pub claim_thumbnail: Option<C2paThumbnail>,
    #[serde(skip)]
    pub ingredient_thumbnail: Option<C2paThumbnail>,
}

/// True for IPTC digital source types that declare generative AI, given the full IPTC URI
/// or its last path component (Swift `C2PAFormatting.isGenerativeAI`).
pub fn is_generative_ai_source_type(raw: &str) -> bool {
    let key = raw.split('/').rfind(|s| !s.is_empty()).unwrap_or(raw);
    matches!(
        key,
        "trainedAlgorithmicMedia" | "compositeWithTrainedAlgorithmicMedia" | "compositeSynthetic"
    )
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
    let mut details = AssertionDetails::default();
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
                if let Some(a_lbl) = assertion.description.label.as_deref() {
                    assertion_labels.push(a_lbl.to_string());
                    details.read(a_lbl, assertion);
                }
            }
        }
    }

    if claim.assertion_labels.is_empty() {
        claim.assertion_labels = assertion_labels;
    }

    let AssertionDetails {
        actions,
        ingredients,
        mut authors,
        copyright,
        training_mining,
        has_identity_assertion,
        claim_thumbnail,
        ingredient_thumbnail,
    } = details;
    let mut seen = std::collections::HashSet::new();
    authors.retain(|a| !a.is_empty() && seen.insert(a.clone()));
    let is_ai_generated = actions.iter().any(|a| {
        a.digital_source_type
            .as_deref()
            .is_some_and(is_generative_ai_source_type)
    });

    Some(C2paManifest {
        label,
        claim,
        signature,
        actions,
        is_ai_generated,
        ingredients,
        authors,
        copyright,
        training_mining,
        has_identity_assertion,
        claim_thumbnail,
        ingredient_thumbnail,
    })
}

/// Assertion contents of one manifest, collected in one pass (Swift `C2PAManifestDetails`).
#[derive(Default)]
struct AssertionDetails {
    actions: Vec<C2paAction>,
    ingredients: Vec<C2paIngredient>,
    authors: Vec<String>,
    copyright: Option<String>,
    training_mining: Vec<C2paTrainingPermission>,
    has_identity_assertion: bool,
    claim_thumbnail: Option<C2paThumbnail>,
    ingredient_thumbnail: Option<C2paThumbnail>,
}

impl AssertionDetails {
    fn read(&mut self, label: &str, assertion: &JumbfBox<'_>) {
        let base = assertion_base_label(label);
        if base.starts_with("c2pa.thumbnail.") {
            let Some(thumbnail) = read_thumbnail(assertion) else {
                return;
            };
            let slot = if base.contains("ingredient") {
                &mut self.ingredient_thumbnail
            } else {
                &mut self.claim_thumbnail
            };
            slot.get_or_insert(thumbnail);
            return;
        }
        if base.starts_with("cawg.identity") {
            self.has_identity_assertion = true;
            return;
        }
        let Some(value) = assertion_value(assertion) else {
            return;
        };
        if base.starts_with("c2pa.actions") {
            self.actions.extend(parse_c2pa_actions(&value));
        } else if base.starts_with("c2pa.ingredient") {
            self.ingredients.push(C2paIngredient {
                title: text_field(&value, &["dc:title", "title"]),
                format: text_field(&value, &["dc:format", "format"]),
                relationship: text_field(&value, &["relationship"]),
            });
        } else if base == "stds.schema-org.CreativeWork" {
            if let Some(author) = value.get_str("author") {
                self.authors.extend(person_names(author));
            }
            if self.copyright.is_none() {
                self.copyright = text_field(&value, &["copyrightNotice"]).or_else(|| {
                    value
                        .get_str("copyrightHolder")
                        .and_then(|h| person_names(h).into_iter().next())
                });
            }
        } else if base.starts_with("stds.iptc") {
            if let Some(creators) = value.get_str("dc:creator") {
                self.authors.extend(person_names(creators));
            }
            if self.copyright.is_none() {
                self.copyright = value.get_str("dc:rights").and_then(localized_text);
            }
        } else if base == "c2pa.training-mining" || base == "cawg.training-mining" {
            self.training_mining.extend(parse_training_mining(&value));
        }
    }
}

/// An assertion label without its `__N` instance suffix (`c2pa.ingredient__1`).
fn assertion_base_label(label: &str) -> &str {
    match label.rfind("__") {
        Some(i)
            if i + 2 < label.len() && label[i + 2..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            &label[..i]
        }
        _ => label,
    }
}

/// The assertion's CBOR or JSON content, as CBOR.
fn assertion_value(assertion: &JumbfBox<'_>) -> Option<CborValue> {
    assertion.content_boxes.iter().find_map(|b| match &b.box_type {
        b"cbor" => decode_cbor(b.data).ok(),
        b"json" => serde_json::from_slice::<serde_json::Value>(b.data)
            .ok()
            .map(json_to_cbor),
        _ => None,
    })
}

fn json_to_cbor(value: serde_json::Value) -> CborValue {
    use serde_json::Value;
    match value {
        Value::Null => CborValue::Null,
        Value::Bool(b) => CborValue::Bool(b),
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => CborValue::Unsigned(u),
            (None, Some(i)) => CborValue::Negative(i as i128),
            _ => CborValue::Float(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => CborValue::Text(s),
        Value::Array(items) => CborValue::Array(items.into_iter().map(json_to_cbor).collect()),
        Value::Object(map) => CborValue::Map(
            map.into_iter()
                .map(|(k, v)| (CborValue::Text(k), json_to_cbor(v)))
                .collect(),
        ),
    }
}

/// The first non-empty text value among `keys`.
fn text_field(value: &CborValue, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .get_str(key)
            .and_then(CborValue::as_text)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Names from a schema.org `author` / `copyrightHolder` or an IPTC `dc:creator`: a string,
/// a `{ "name": … }` object, or a list of either.
fn person_names(value: &CborValue) -> Vec<String> {
    let one = |v: &CborValue| {
        v.as_text()
            .map(str::to_string)
            .or_else(|| text_field(v, &["name"]))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    match value.as_array() {
        Some(items) => items.iter().filter_map(one).collect(),
        None => one(value).into_iter().collect(),
    }
}

/// A plain string, or the first entry of a language-alternative map or list.
fn localized_text(value: &CborValue) -> Option<String> {
    if let Some(text) = value.as_text() {
        let text = text.trim();
        return (!text.is_empty()).then(|| text.to_string());
    }
    if let Some(items) = value.as_array() {
        return items.iter().find_map(localized_text);
    }
    value
        .as_map()?
        .iter()
        .find_map(|(_, v)| localized_text(v))
}

fn parse_training_mining(value: &CborValue) -> Vec<C2paTrainingPermission> {
    let Some(entries) = value.get_str("entries").and_then(CborValue::as_map) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(key, entry)| {
            Some(C2paTrainingPermission {
                category: key.as_text()?.to_string(),
                usage: text_field(entry, &["use"])?,
                constraint_info: text_field(entry, &["constraint_info"]),
            })
        })
        .collect()
}

/// Reads an embedded-file thumbnail assertion: a `bfdb` description (toggles, media type)
/// and the image bytes in `bidb`.
fn read_thumbnail(assertion: &JumbfBox<'_>) -> Option<C2paThumbnail> {
    const MAX_THUMBNAIL_BYTES: usize = 16 * 1024 * 1024;
    let data = assertion
        .content_boxes
        .iter()
        .find(|b| &b.box_type == b"bidb")?
        .data;
    if data.is_empty() || data.len() > MAX_THUMBNAIL_BYTES {
        return None;
    }
    let media_type = assertion
        .content_boxes
        .iter()
        .find(|b| &b.box_type == b"bfdb")
        .and_then(|b| {
            let mut reader = BinaryReader::new(b.data);
            reader.read_u8().ok()?;
            reader.read_c_string().ok()
        })
        .filter(|s| !s.is_empty());
    Some(C2paThumbnail {
        media_type,
        data: data.to_vec(),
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
            claim.claim_generator_info_name = Some(name.to_string());
            claim.claim_generator_version = info_obj
                .get_str("version")
                .and_then(CborValue::as_text)
                .map(str::to_string);
        }
    }

    // Extract referenced assertion labels (v1 `assertions`; v2 created, then gathered)
    let refs: Vec<&CborValue> = match val.get_str("assertions").and_then(CborValue::as_array) {
        Some(arr) => arr.iter().collect(),
        None => ["created_assertions", "gathered_assertions"]
            .iter()
            .filter_map(|key| val.get_str(key).and_then(CborValue::as_array))
            .flatten()
            .collect(),
    };
    for item in refs {
        if let Some(url) = item.get_str("url").and_then(CborValue::as_text) {
            let short = url.rsplit('/').next().unwrap_or(url);
            claim.assertion_labels.push(short.to_string());
        }
    }
    claim.redacted_assertion_count = val
        .get_str("redacted_assertions")
        .and_then(CborValue::as_array)
        .map_or(0, <[CborValue]>::len);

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
        let description = text_field(item, &["description"]).or_else(|| {
            item.get_str("parameters")
                .and_then(|p| text_field(p, &["description"]))
        });
        out.push(C2paAction {
            action: action.to_string(),
            software_agent,
            digital_source_type,
            when,
            description,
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

    // RFC 3161 time-stamp tokens in the unprotected header (`sigTst2` in v2, `sigTst` in v1).
    let tokens: Vec<&[u8]> = ["sigTst2", "sigTst"]
        .iter()
        .filter_map(|key| arr[1].get_str(key))
        .filter_map(|tst| tst.get_str("tstTokens").and_then(CborValue::as_array))
        .flatten()
        .filter_map(|token| token.get_str("val").and_then(CborValue::as_bytes))
        .filter(|token| !token.is_empty())
        .collect();
    info.has_timestamp = !tokens.is_empty();
    info.timestamp = tokens.into_iter().find_map(timestamp_signing_time);

    info.signed = arr
        .get(3)
        .and_then(CborValue::as_bytes)
        .is_some_and(|sig| !sig.is_empty());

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
    let Some(chain) = map.get_int(33).or_else(|| map.get_str("x5chain")) else {
        return;
    };
    let leaf = if let Some(single_cert) = chain.as_bytes() {
        info.cert_count = 1;
        single_cert
    } else if let Some(certs) = chain.as_array() {
        info.cert_count = certs.len();
        match certs.first().and_then(CborValue::as_bytes) {
            Some(first_der) => first_der,
            None => return,
        }
    } else {
        return;
    };
    match read_certificate(leaf) {
        Some(cert) => {
            info.signer_name = cert.common_name;
            info.signer_organization = cert.organization;
            info.issuer = cert.issuer;
            info.certificate_expiry = cert.expiry;
        }
        None => info.signer_name = extract_x509_subject_cn(leaf),
    }
}

/// Signer details from a DER X.509 certificate (Swift `C2PACertificateReader`).
#[derive(Debug, Default, PartialEq, Eq)]
struct CertificateDetails {
    common_name: Option<String>,
    organization: Option<String>,
    /// Issuer organization, else issuer common name.
    issuer: Option<String>,
    /// `notAfter`, in seconds since 1970 (UTC).
    expiry: Option<i64>,
}

const OID_COMMON_NAME: [u8; 3] = [0x55, 0x04, 0x03];
const OID_ORGANIZATION: [u8; 3] = [0x55, 0x04, 0x0A];

/// Walks `Certificate → TBSCertificate → issuer, validity, subject`.
fn read_certificate(der: &[u8]) -> Option<CertificateDetails> {
    let (0x30, certificate, _) = der_read(der)? else {
        return None;
    };
    let (0x30, tbs, _) = der_read(certificate)? else {
        return None;
    };
    let mut fields = der_children(tbs).into_iter();
    let mut serial = fields.next()?;
    if serial.0 == 0xA0 {
        serial = fields.next()?; // explicit [0] version
    }
    if serial.0 != 0x02 {
        return None;
    }
    let _signature_algorithm = fields.next()?;
    let (0x30, issuer) = fields.next()? else {
        return None;
    };
    let (0x30, validity) = fields.next()? else {
        return None;
    };
    let (0x30, subject) = fields.next()? else {
        return None;
    };
    let issuer = name_attributes(issuer);
    let subject = name_attributes(subject);
    let attribute = |attrs: &[(&[u8], String)], oid: &[u8]| {
        attrs
            .iter()
            .rev()
            .find(|(o, _)| *o == oid)
            .map(|(_, v)| v.clone())
    };
    Some(CertificateDetails {
        common_name: attribute(&subject, &OID_COMMON_NAME),
        organization: attribute(&subject, &OID_ORGANIZATION),
        issuer: attribute(&issuer, &OID_ORGANIZATION)
            .or_else(|| attribute(&issuer, &OID_COMMON_NAME)),
        expiry: der_children(validity)
            .get(1)
            .and_then(|(tag, value)| der_time(*tag, value)),
    })
}

/// One DER TLV: `(tag, content, rest)`. Only low-number tags, as X.509 uses.
fn der_read(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = data.split_first()?;
    if tag & 0x1F == 0x1F {
        return None;
    }
    let (&first, mut rest) = rest.split_first()?;
    let len = if first < 0x80 {
        first as usize
    } else {
        let n = (first & 0x7F) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |acc, &b| (acc << 8) | b as usize);
        rest = &rest[n..];
        len
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

fn der_children(mut content: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while let Some((tag, value, rest)) = der_read(content) {
        out.push((tag, value));
        content = rest;
    }
    out
}

/// `Name → RDN SET → AttributeTypeAndValue (OID, string)`, in certificate order.
fn name_attributes(name: &[u8]) -> Vec<(&[u8], String)> {
    let mut out = Vec::new();
    for (tag, rdn) in der_children(name) {
        if tag != 0x31 {
            continue;
        }
        for (tag, attribute) in der_children(rdn) {
            if tag != 0x30 {
                continue;
            }
            if let [(0x06, oid), (value_tag, value), ..] = der_children(attribute).as_slice()
                && let Some(text) = der_string(*value_tag, value)
            {
                out.push((*oid, text));
            }
        }
    }
    out
}

fn der_string(tag: u8, value: &[u8]) -> Option<String> {
    let text = match tag {
        // UTF8String, PrintableString, TeletexString, IA5String, VisibleString
        0x0C | 0x13 | 0x14 | 0x16 | 0x1A => String::from_utf8_lossy(value).into_owned(),
        // BMPString (UTF-16BE)
        0x1E => {
            let units: Vec<u16> = value
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A DER `UTCTime` (`YYMMDDHHMM[SS]Z`) or `GeneralizedTime`, in seconds since 1970.
fn der_time(tag: u8, value: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(value).ok()?;
    match tag {
        0x17 => {
            let body = text.strip_suffix('Z')?;
            if !(body.len() == 10 || body.len() == 12) || !body.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let yy: i64 = body[0..2].parse().ok()?;
            let year = if yy < 50 { 2000 + yy } else { 1900 + yy };
            let seconds = if body.len() == 12 { &body[10..12] } else { "00" };
            civil_epoch(year, &format!("{}{seconds}", &body[2..10]))
        }
        0x18 => generalized_time(text),
        _ => None,
    }
}

/// `YYYYMMDDHHMMSS[.fff]Z`, in seconds since 1970.
fn generalized_time(text: &str) -> Option<i64> {
    let body = text.strip_suffix('Z')?;
    let whole = body.split('.').next().unwrap_or(body);
    if whole.len() != 14 || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    civil_epoch(whole[0..4].parse().ok()?, &whole[4..14])
}

/// `year` plus `MMDDHHMMSS` in UTC, in seconds since 1970.
fn civil_epoch(year: i64, rest: &str) -> Option<i64> {
    let field = |i: usize| rest.get(i..i + 2)?.parse::<i64>().ok();
    let (month, day) = (field(0)?, field(2)?);
    let (hour, minute, second) = (field(4)?, field(6)?, field(8)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days from 1970-01-01 (Howard Hinnant's `days_from_civil`).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// The signing time in an RFC 3161 time-stamp token, without full CMS parsing: the token's
/// TSTInfo (which holds `genTime`) precedes its certificates, so the first well-formed DER
/// GeneralizedTime is the time-stamp (Swift `C2PATimestampReader`).
fn timestamp_signing_time(token: &[u8]) -> Option<i64> {
    const YEAR_2000: i64 = 946_684_800;
    const YEAR_2101: i64 = 4_133_980_800;
    (0..token.len().saturating_sub(2)).find_map(|i| {
        if token[i] != 0x18 {
            return None;
        }
        let len = token[i + 1] as usize;
        let text = token.get(i + 2..i + 2 + len)?;
        if !(15..=24).contains(&len) {
            return None;
        }
        // Reject implausible matches (stray bytes that happen to look like a time).
        generalized_time(std::str::from_utf8(text).ok()?)
            .filter(|t| (YEAR_2000..YEAR_2101).contains(t))
    })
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

    /// Minimal CBOR encoder for building test manifests.
    fn cbor(value: &CborValue) -> Vec<u8> {
        fn head(out: &mut Vec<u8>, major: u8, n: u64) {
            let m = major << 5;
            match n {
                0..=23 => out.push(m | n as u8),
                24..=0xFF => out.extend([m | 24, n as u8]),
                0x100..=0xFFFF => {
                    out.push(m | 25);
                    out.extend((n as u16).to_be_bytes());
                }
                _ => {
                    out.push(m | 26);
                    out.extend((n as u32).to_be_bytes());
                }
            }
        }
        let mut out = Vec::new();
        match value {
            CborValue::Unsigned(n) => head(&mut out, 0, *n),
            CborValue::Negative(n) => head(&mut out, 1, (-1 - *n) as u64),
            CborValue::Bytes(b) => {
                head(&mut out, 2, b.len() as u64);
                out.extend(b);
            }
            CborValue::Text(s) => {
                head(&mut out, 3, s.len() as u64);
                out.extend(s.as_bytes());
            }
            CborValue::Array(items) => {
                head(&mut out, 4, items.len() as u64);
                items.iter().for_each(|i| out.extend(cbor(i)));
            }
            CborValue::Map(pairs) => {
                head(&mut out, 5, pairs.len() as u64);
                for (k, v) in pairs {
                    out.extend(cbor(k));
                    out.extend(cbor(v));
                }
            }
            CborValue::Tag(tag, inner) => {
                head(&mut out, 6, *tag);
                out.extend(cbor(inner));
            }
            CborValue::Bool(b) => out.push(if *b { 0xF5 } else { 0xF4 }),
            CborValue::Null => out.push(0xF6),
            CborValue::Float(_) => unimplemented!(),
        }
        out
    }

    fn text(s: &str) -> CborValue {
        CborValue::Text(s.to_string())
    }

    fn map(pairs: &[(&str, CborValue)]) -> CborValue {
        CborValue::Map(pairs.iter().map(|(k, v)| (text(k), v.clone())).collect())
    }

    /// One DER TLV.
    fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match content.len() {
            n @ 0..=0x7F => out.push(n as u8),
            n @ 0x80..=0xFF => out.extend([0x81, n as u8]),
            n => {
                out.push(0x82);
                out.extend((n as u16).to_be_bytes());
            }
        }
        out.extend(content);
        out
    }

    fn der_name(attrs: &[(&[u8; 3], &str)]) -> Vec<u8> {
        let rdns: Vec<u8> = attrs
            .iter()
            .flat_map(|(oid, value)| {
                let atv = [tlv(0x06, *oid), tlv(0x0C, value.as_bytes())].concat();
                tlv(0x31, &tlv(0x30, &atv))
            })
            .collect();
        tlv(0x30, &rdns)
    }

    /// A certificate with just the fields the reader walks, then a stub key and signature.
    fn certificate(issuer: &[(&[u8; 3], &str)], subject: &[(&[u8; 3], &str)]) -> Vec<u8> {
        let ecdsa_sha256 = tlv(0x30, &tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]));
        let validity = [
            tlv(0x17, b"250101000000Z"),
            tlv(0x18, b"20301231235959Z"),
        ]
        .concat();
        let tbs = [
            tlv(0xA0, &tlv(0x02, &[2])),
            tlv(0x02, &[0x01, 0x23]),
            ecdsa_sha256.clone(),
            der_name(issuer),
            tlv(0x30, &validity),
            der_name(subject),
            tlv(0x30, &[ecdsa_sha256.clone(), tlv(0x03, &[0, 4, 1, 2])].concat()),
        ]
        .concat();
        tlv(
            0x30,
            &[tlv(0x30, &tbs), ecdsa_sha256, tlv(0x03, &[0, 0x30, 0x00])].concat(),
        )
    }

    #[test]
    fn reads_signer_issuer_and_expiry_from_the_leaf_certificate() {
        let cert = certificate(
            &[(&OID_COMMON_NAME, "Root CA"), (&OID_ORGANIZATION, "Trust Co")],
            &[(&OID_ORGANIZATION, "Example Films"), (&OID_COMMON_NAME, "Camera 7")],
        );
        let details = read_certificate(&cert).unwrap();
        assert_eq!(details.common_name.as_deref(), Some("Camera 7"));
        assert_eq!(details.organization.as_deref(), Some("Example Films"));
        assert_eq!(details.issuer.as_deref(), Some("Trust Co"));
        // 2030-12-31 23:59:59 UTC
        assert_eq!(details.expiry, Some(1_924_991_999));

        // Without an issuer organization, the issuer's common name stands in.
        let cert = certificate(&[(&OID_COMMON_NAME, "Root CA")], &[(&OID_COMMON_NAME, "Solo")]);
        let details = read_certificate(&cert).unwrap();
        assert_eq!(details.issuer.as_deref(), Some("Root CA"));
        assert_eq!(details.organization, None);
    }

    #[test]
    fn reads_der_times() {
        assert_eq!(der_time(0x17, b"700101000000Z"), Some(0));
        assert_eq!(der_time(0x17, b"491231235959Z"), Some(2_524_607_999));
        assert_eq!(der_time(0x18, b"20240229120000Z"), Some(1_709_208_000));
        assert_eq!(der_time(0x18, b"20240229120000.250Z"), Some(1_709_208_000));
        assert_eq!(der_time(0x18, b"20241301000000Z"), None);
        assert_eq!(der_time(0x18, b"20240229120000+0100"), None);
    }

    #[test]
    fn finds_the_signing_time_in_a_time_stamp_token() {
        // Stray 0x18 bytes before the real GeneralizedTime must not match.
        let mut token = vec![0x30, 0x18, 0x02, 0x01, 0x18, 0x03, b'x', b'y', b'z'];
        token.extend(tlv(0x18, b"20260315083000.5Z"));
        token.extend(tlv(0x18, b"20240101000000Z")); // a later certificate date
        // 2026-03-15 08:30:00 UTC
        assert_eq!(timestamp_signing_time(&token), Some(1_773_563_400));
        // Years outside 2000…2100 are rejected as implausible.
        assert_eq!(timestamp_signing_time(&tlv(0x18, b"19990101000000Z")), None);
    }

    /// A v2 manifest with a signature, time-stamp, and the assertions Swift shows.
    fn detailed_manifest(label: &str, generator: &str, signer: &str) -> Vec<u8> {
        let claim = map(&[
            (
                "claim_generator_info",
                CborValue::Array(vec![map(&[("name", text(generator)), ("version", text("2.1"))])]),
            ),
            ("dc:title", text("Finished.mp4")),
            ("dc:format", text("video/mp4")),
            (
                "created_assertions",
                CborValue::Array(vec![map(&[(
                    "url",
                    text("self#jumbf=c2pa.assertions/c2pa.actions.v2"),
                )])]),
            ),
            (
                "redacted_assertions",
                CborValue::Array(vec![text("a"), text("b")]),
            ),
        ]);
        let mut claim_body = BinaryWriter::new();
        claim_body.write_iso_box(b"cbor", &cbor(&claim));
        let claim_box = make_jumb(b"c2cl", "c2pa.claim.v2", claim_body.as_slice());

        let cert = certificate(
            &[(&OID_ORGANIZATION, "Trust Co")],
            &[(&OID_COMMON_NAME, signer), (&OID_ORGANIZATION, "Example Films")],
        );
        let protected = map(&[]);
        let protected = match protected {
            CborValue::Map(mut pairs) => {
                pairs.push((CborValue::Unsigned(1), CborValue::Negative(-7)));
                pairs.push((CborValue::Unsigned(33), CborValue::Bytes(cert)));
                CborValue::Map(pairs)
            }
            _ => unreachable!(),
        };
        let token = tlv(0x30, &tlv(0x18, b"20260315083000Z"));
        let unprotected = map(&[(
            "sigTst2",
            map(&[(
                "tstTokens",
                CborValue::Array(vec![map(&[("val", CborValue::Bytes(token))])]),
            )]),
        )]);
        let cose = CborValue::Tag(
            18,
            Box::new(CborValue::Array(vec![
                CborValue::Bytes(cbor(&protected)),
                unprotected,
                CborValue::Null,
                CborValue::Bytes(vec![7; 64]),
            ])),
        );
        let mut sig_body = BinaryWriter::new();
        sig_body.write_iso_box(b"cbor", &cbor(&cose));
        let sig_box = make_jumb(b"c2cs", "c2pa.signature", sig_body.as_slice());

        let assertion = |label: &str, kind: &[u8; 4], body: Vec<u8>| {
            let mut content = BinaryWriter::new();
            content.write_iso_box(kind, &body);
            make_jumb(b"cbor", label, content.as_slice())
        };
        let actions = map(&[(
            "actions",
            CborValue::Array(vec![
                map(&[
                    ("action", text("c2pa.created")),
                    (
                        "digitalSourceType",
                        text("http://cv.iptc.org/newscodes/digitalsourcetype/digitalCapture"),
                    ),
                ]),
                map(&[
                    ("action", text("c2pa.edited")),
                    ("softwareAgent", map(&[("name", text("Editor 3"))])),
                    ("description", text("Generative fill")),
                    (
                        "digitalSourceType",
                        text("http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia"),
                    ),
                ]),
            ]),
        )]);
        let ingredient = map(&[
            ("dc:title", text("Camera.mov")),
            ("dc:format", text("video/quicktime")),
            ("relationship", text("parentOf")),
        ]);
        let training = map(&[(
            "entries",
            map(&[
                ("c2pa.ai_generative_training", map(&[("use", text("notAllowed"))])),
                (
                    "c2pa.data_mining",
                    map(&[("use", text("constrained")), ("constraint_info", text("ask first"))]),
                ),
            ]),
        )]);
        let creative_work = br#"{"@type":"CreativeWork","author":[{"@type":"Person","name":"Ada Example"},{"name":"Ada Example"}],"copyrightNotice":"(c) 2026 Example Films"}"#;
        let iptc = br#"{"dc:creator":["Ada Example","Bo Example"],"dc:rights":"ignored once set"}"#;
        let mut thumb_desc = vec![0x00];
        thumb_desc.extend(b"image/jpeg\0");
        let mut thumb = BinaryWriter::new();
        thumb.write_iso_box(b"bfdb", &thumb_desc);
        thumb.write_iso_box(b"bidb", &[0xFF, 0xD8, 0xFF, 0xD9]);
        let mut ingredient_thumb = BinaryWriter::new();
        ingredient_thumb.write_iso_box(b"bidb", &[0x89, b'P', b'N', b'G']);

        let assertions = [
            assertion("c2pa.actions.v2", b"cbor", cbor(&actions)),
            assertion("c2pa.ingredient.v3", b"cbor", cbor(&ingredient)),
            assertion("c2pa.training-mining", b"cbor", cbor(&training)),
            assertion("stds.schema-org.CreativeWork", b"json", creative_work.to_vec()),
            assertion("stds.iptc", b"json", iptc.to_vec()),
            assertion("cawg.identity", b"cbor", cbor(&map(&[]))),
            make_jumb(b"bfdb", "c2pa.thumbnail.claim.jpeg", thumb.as_slice()),
            make_jumb(b"bfdb", "c2pa.thumbnail.ingredient__1.png", ingredient_thumb.as_slice()),
        ]
        .concat();
        let assertion_store = make_jumb(b"c2as", "c2pa.assertions", &assertions);
        make_jumb(
            b"c2ma",
            label,
            &[claim_box, assertion_store, sig_box].concat(),
        )
    }

    #[test]
    fn parses_signature_and_assertion_details() {
        let store = make_jumb(
            b"c2pa",
            "c2pa",
            &[
                detailed_manifest("urn:c2pa:first", "Camera App", "Camera 7"),
                detailed_manifest("urn:c2pa:second", "Editor", "Desk 2"),
            ]
            .concat(),
        );
        let parsed = parse_c2pa_manifest_store(&store, "Test").unwrap();
        assert_eq!(parsed.manifests.len(), 2);
        let m = parsed.active_manifest().unwrap();
        assert_eq!(m.label, "urn:c2pa:second");

        assert_eq!(m.claim.claim_generator, "Editor");
        assert_eq!(m.claim.claim_generator_info_name.as_deref(), Some("Editor"));
        assert_eq!(m.claim.claim_generator_version.as_deref(), Some("2.1"));
        assert_eq!(m.claim.format.as_deref(), Some("video/mp4"));
        assert_eq!(m.claim.assertion_labels, vec!["c2pa.actions.v2"]);
        assert_eq!(m.claim.redacted_assertion_count, 2);

        let sig = &m.signature;
        assert!(sig.signed);
        assert_eq!(sig.algorithm.as_deref(), Some("ES256"));
        assert_eq!(sig.cert_count, 1);
        assert_eq!(sig.signer_description().as_deref(), Some("Desk 2 (Example Films)"));
        assert_eq!(sig.issuer.as_deref(), Some("Trust Co"));
        assert_eq!(sig.certificate_expiry, Some(1_924_991_999));
        assert!(sig.has_timestamp);
        assert_eq!(sig.timestamp, Some(1_773_563_400));

        assert_eq!(m.actions.len(), 2);
        assert_eq!(m.actions[1].software_agent.as_deref(), Some("Editor 3"));
        assert_eq!(m.actions[1].description.as_deref(), Some("Generative fill"));
        assert!(m.is_ai_generated);
        assert_eq!(
            m.ingredients,
            vec![C2paIngredient {
                title: Some("Camera.mov".into()),
                format: Some("video/quicktime".into()),
                relationship: Some("parentOf".into()),
            }]
        );
        assert_eq!(m.training_mining.len(), 2);
        assert_eq!(m.training_mining[0].category, "c2pa.ai_generative_training");
        assert_eq!(m.training_mining[0].usage, "notAllowed");
        assert_eq!(m.training_mining[1].constraint_info.as_deref(), Some("ask first"));
        assert_eq!(m.authors, vec!["Ada Example", "Bo Example"]);
        assert_eq!(m.copyright.as_deref(), Some("(c) 2026 Example Films"));
        assert!(m.has_identity_assertion);

        let claim_thumb = m.claim_thumbnail.as_ref().unwrap();
        assert_eq!(claim_thumb.media_type.as_deref(), Some("image/jpeg"));
        assert_eq!(claim_thumb.data, vec![0xFF, 0xD8, 0xFF, 0xD9]);
        let ingredient_thumb = m.ingredient_thumbnail.as_ref().unwrap();
        assert_eq!(ingredient_thumb.media_type, None);
        assert_eq!(ingredient_thumb.data, vec![0x89, b'P', b'N', b'G']);
    }

    #[test]
    fn unsigned_manifests_and_plain_algorithmic_media_are_not_flagged() {
        let actions = map(&[(
            "actions",
            CborValue::Array(vec![map(&[
                ("action", text("c2pa.created")),
                ("digitalSourceType", text("http://cv.iptc.org/newscodes/digitalsourcetype/algorithmicMedia")),
            ])]),
        )]);
        let mut content = BinaryWriter::new();
        content.write_iso_box(b"cbor", &cbor(&actions));
        let assertion = make_jumb(b"cbor", "c2pa.actions", content.as_slice());
        let assertion_store = make_jumb(b"c2as", "c2pa.assertions", &assertion);
        let manifest = make_jumb(b"c2ma", "urn:c2pa:plain", &assertion_store);
        let store = make_jumb(b"c2pa", "c2pa", &manifest);
        let m = parse_c2pa_manifest_store(&store, "Test").unwrap().manifests.remove(0);
        assert!(!m.signature.signed);
        assert!(!m.is_ai_generated);

        assert!(is_generative_ai_source_type("trainedAlgorithmicMedia"));
        assert!(is_generative_ai_source_type(
            "http://cv.iptc.org/newscodes/digitalsourcetype/compositeSynthetic/"
        ));
        assert!(!is_generative_ai_source_type("algorithmicallyEnhanced"));
    }

    #[test]
    fn strips_assertion_instance_suffixes() {
        assert_eq!(assertion_base_label("c2pa.ingredient__12"), "c2pa.ingredient");
        assert_eq!(assertion_base_label("c2pa.thumbnail.ingredient__1.png"), "c2pa.thumbnail.ingredient__1.png");
        assert_eq!(assertion_base_label("odd__"), "odd__");
        assert_eq!(assertion_base_label("c2pa.actions"), "c2pa.actions");
    }
}
