//! Content Credentials rows for the metadata view and its comparison export, in Swift's
//! order and wording (`C2PADisplayField` and `C2PAMetadata.displayValue(for:)` in
//! `Logic/Metadata/C2PADetails.swift`).

use crate::metadata::format_local_date_time;
use amc_metadata::{
    C2paAction, C2paClaim, C2paData, C2paIngredient, C2paManifest, C2paTrainingPermission,
};

/// One Content Credentials row, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum C2paDisplayField {
    SignedBy,
    Issuer,
    SignedAt,
    Algorithm,
    CertificateExpiry,
    App,
    ClaimGenerator,
    Title,
    Format,
    Authors,
    Copyright,
    SourceType,
    Actions,
    Ingredients,
    TrainingMining,
    Identity,
    Redactions,
    History,
    Manifest,
    Assertions,
}

impl C2paDisplayField {
    pub const ALL: [Self; 20] = [
        Self::SignedBy,
        Self::Issuer,
        Self::SignedAt,
        Self::Algorithm,
        Self::CertificateExpiry,
        Self::App,
        Self::ClaimGenerator,
        Self::Title,
        Self::Format,
        Self::Authors,
        Self::Copyright,
        Self::SourceType,
        Self::Actions,
        Self::Ingredients,
        Self::TrainingMining,
        Self::Identity,
        Self::Redactions,
        Self::History,
        Self::Manifest,
        Self::Assertions,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SignedBy => "Signed By",
            Self::Issuer => "Certificate Issuer",
            Self::SignedAt => "Signed At",
            Self::Algorithm => "Signature Algorithm",
            Self::CertificateExpiry => "Certificate Valid Until",
            Self::App => "App or Device",
            Self::ClaimGenerator => "Claim Generator",
            Self::Title => "Title",
            Self::Format => "Format",
            Self::Authors => "Author",
            Self::Copyright => "Copyright",
            Self::SourceType => "Source Type",
            Self::Actions => "Actions",
            Self::Ingredients => "Ingredients",
            Self::TrainingMining => "AI Training and Mining",
            Self::Identity => "Identity Assertion",
            Self::Redactions => "Redactions",
            Self::History => "Edit History",
            Self::Manifest => "Active Manifest",
            Self::Assertions => "Assertions",
        }
    }
}

/// The value shown for `field`, from the active manifest (and, for Edit History, the whole
/// store). `None` hides the row.
pub fn c2pa_display_value(data: &C2paData, field: C2paDisplayField) -> Option<String> {
    let manifest = data.active_manifest()?;
    let claim = &manifest.claim;
    let sig = &manifest.signature;
    // Signer details exist only for signed manifests (Swift leaves `signature` nil otherwise).
    let signed = sig.signed.then_some(sig);
    let value = match field {
        C2paDisplayField::SignedBy => Some(if sig.signed {
            sig.signer_description()
                .unwrap_or_else(|| "Signed (signer not readable)".to_string())
        } else {
            "Not signed".to_string()
        }),
        C2paDisplayField::Issuer => signed.and_then(|s| s.issuer.clone()),
        C2paDisplayField::SignedAt => signed.and_then(|s| match s.timestamp {
            Some(t) => Some(format!("{} (time-stamped)", format_local_date_time(t))),
            None => s.has_timestamp.then(|| "Time-stamped".to_string()),
        }),
        C2paDisplayField::Algorithm => signed.and_then(|s| s.algorithm.clone()),
        C2paDisplayField::CertificateExpiry => signed
            .and_then(|s| s.certificate_expiry)
            .map(format_local_date_time),
        C2paDisplayField::App => app_description(claim),
        C2paDisplayField::ClaimGenerator => {
            // Only worth a row when it says more than the app name and version.
            let generator = claim.claim_generator.as_str();
            (!generator.is_empty()
                && app_description(claim).as_deref() != Some(generator)
                && claim.claim_generator_info_name.as_deref() != Some(generator))
            .then(|| generator.to_string())
        }
        C2paDisplayField::Title => claim.title.clone(),
        C2paDisplayField::Format => claim
            .format
            .as_deref()
            .map(|mime| format!("{} ({mime})", mime_name(mime))),
        C2paDisplayField::Authors => {
            (!manifest.authors.is_empty()).then(|| manifest.authors.join(", "))
        }
        C2paDisplayField::Copyright => manifest.copyright.clone(),
        C2paDisplayField::SourceType => manifest
            .actions
            .iter()
            .find_map(|a| a.digital_source_type.as_deref())
            .map(digital_source_type_name),
        C2paDisplayField::Actions => join_lines(manifest.actions.iter().map(action_summary)),
        C2paDisplayField::Ingredients => {
            join_lines(manifest.ingredients.iter().map(ingredient_summary))
        }
        C2paDisplayField::TrainingMining => {
            join_lines(manifest.training_mining.iter().map(training_summary))
        }
        C2paDisplayField::Identity => manifest
            .has_identity_assertion
            .then(|| "Present (CAWG identity)".to_string()),
        C2paDisplayField::Redactions => match claim.redacted_assertion_count {
            0 => None,
            1 => Some("1 assertion redacted".to_string()),
            n => Some(format!("{n} assertions redacted")),
        },
        C2paDisplayField::History => (data.manifests.len() > 1).then(|| {
            data.manifests
                .iter()
                .enumerate()
                .map(|(i, m)| format!("{}. {}", i + 1, history_summary(m)))
                .collect::<Vec<_>>()
                .join("\n")
        }),
        C2paDisplayField::Manifest => Some(manifest.label.clone()),
        C2paDisplayField::Assertions => {
            (!claim.assertion_labels.is_empty()).then(|| claim.assertion_labels.join(", "))
        }
    };
    value.filter(|v| !v.trim().is_empty())
}

/// Every visible Content Credentials row, in Swift's order.
pub fn c2pa_display_rows(data: &C2paData) -> Vec<(&'static str, String)> {
    C2paDisplayField::ALL
        .iter()
        .filter_map(|&field| Some((field.label(), c2pa_display_value(data, field)?)))
        .collect()
}

/// Whether any manifest in the store declares generative AI (Swift `declaresGenerativeAI`).
pub fn c2pa_declares_generative_ai(data: &C2paData) -> bool {
    data.manifests.iter().any(|m| m.is_ai_generated)
}

/// "Adobe Premiere Pro 25.1", falling back to the raw claim generator string.
fn app_description(claim: &C2paClaim) -> Option<String> {
    match claim.claim_generator_info_name.as_deref() {
        Some(name) if !name.is_empty() => Some(match &claim.claim_generator_version {
            Some(version) => format!("{name} {version}"),
            None => name.to_string(),
        }),
        _ => (!claim.claim_generator.is_empty()).then(|| claim.claim_generator.clone()),
    }
}

fn join_lines(lines: impl Iterator<Item = String>) -> Option<String> {
    let lines: Vec<String> = lines.collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// "Color Adjustments — Adobe Premiere Pro 25.1 (Generative fill)".
fn action_summary(action: &C2paAction) -> String {
    let mut text = action_name(&action.action);
    if let Some(agent) = action.software_agent.as_deref().filter(|s| !s.is_empty()) {
        text.push_str(&format!(" — {agent}"));
    }
    if let Some(description) = action.description.as_deref().filter(|s| !s.is_empty()) {
        text.push_str(&format!(" ({description})"));
    }
    text
}

/// "Camera.mov (QuickTime, source)".
fn ingredient_summary(ingredient: &C2paIngredient) -> String {
    let details: Vec<String> = [
        ingredient.format.as_deref().map(mime_name),
        ingredient
            .relationship
            .as_deref()
            .map(|r| relationship_name(r).to_string()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let name = ingredient.title.as_deref().unwrap_or("Untitled");
    if details.is_empty() {
        name.to_string()
    } else {
        format!("{name} ({})", details.join(", "))
    }
}

/// "Generative AI training: Not allowed".
fn training_summary(permission: &C2paTrainingPermission) -> String {
    let mut text = format!(
        "{}: {}",
        training_category_name(&permission.category),
        training_use_name(&permission.usage)
    );
    if let Some(info) = permission
        .constraint_info
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        text.push_str(&format!(" ({info})"));
    }
    text
}

/// "Camera App 2.1: Created, Edited — signed by Example Films".
fn history_summary(manifest: &C2paManifest) -> String {
    let claim = &manifest.claim;
    let generator = match claim.claim_generator_info_name.as_deref() {
        Some(name) => [Some(name), claim.claim_generator_version.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" "),
        None => claim.claim_generator.clone(),
    };
    let mut text = if generator.is_empty() {
        "Unknown app".to_string()
    } else {
        generator
    };
    if !manifest.actions.is_empty() {
        let actions: Vec<String> = manifest
            .actions
            .iter()
            .map(|a| action_name(&a.action))
            .collect();
        text.push_str(&format!(": {}", actions.join(", ")));
    }
    let sig = &manifest.signature;
    if let Some(signer) = sig
        .signer_organization
        .as_ref()
        .or(sig.signer_name.as_ref())
    {
        text.push_str(&format!(" — signed by {signer}"));
    }
    text
}

/// Human-readable name for a C2PA action, e.g. `c2pa.color_adjustments`.
pub fn action_name(raw: &str) -> String {
    let known = match raw {
        "c2pa.created" => "Created",
        "c2pa.opened" => "Opened",
        "c2pa.placed" => "Placed",
        "c2pa.edited" => "Edited",
        "c2pa.edited.metadata" => "Edited Metadata",
        "c2pa.cropped" => "Cropped",
        "c2pa.resized" => "Resized",
        "c2pa.orientation" => "Rotated or Flipped",
        "c2pa.color_adjustments" => "Color Adjustments",
        "c2pa.filtered" => "Filtered",
        "c2pa.drawing" => "Drawn On",
        "c2pa.converted" => "Converted",
        "c2pa.transcoded" => "Transcoded",
        "c2pa.repackaged" => "Repackaged",
        "c2pa.published" => "Published",
        "c2pa.removed" => "Removed Content",
        "c2pa.redacted" => "Redacted",
        "c2pa.watermarked" | "c2pa.watermarked.bound" | "c2pa.watermarked.unbound" => "Watermarked",
        "c2pa.unknown" => "Unknown Edits",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let stripped = raw.strip_prefix("c2pa.").unwrap_or(raw);
    capitalize_words(&stripped.replace(['_', '.'], " "))
}

/// Foundation's `capitalized`: each word's first letter upper-cased, the rest lower-cased.
fn capitalize_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if at_word_start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            at_word_start = false;
        } else {
            out.push(c);
            at_word_start = true;
        }
    }
    out
}

/// IPTC digital source type name, from the full URI or its last path component.
pub fn digital_source_type_name(raw: &str) -> String {
    let key = raw.split('/').rfind(|s| !s.is_empty()).unwrap_or(raw);
    match key {
        "digitalCapture" => "Digital Capture",
        "computationalCapture" => "Computational Capture",
        "negativeFilm" => "Scanned Negative",
        "positiveFilm" => "Scanned Positive",
        "print" => "Scanned Print",
        "humanEdits" => "Human-Edited",
        "minorHumanEdits" => "Minor Human Edits",
        "compositeWithTrainedAlgorithmicMedia" => "Edited Using Generative AI",
        "algorithmicallyEnhanced" => "Algorithmically Altered",
        "digitalCreation" => "Digital Creation",
        "digitalArt" => "Digital Art",
        "dataDrivenMedia" => "Data-Driven Media",
        "trainedAlgorithmicMedia" => "Created Using Generative AI",
        "algorithmicMedia" => "Pure Algorithmic Media",
        "screenCapture" => "Screen Capture",
        "virtualRecording" => "Virtual Event Recording",
        "composite" => "Composite (Unspecified Elements)",
        "compositeCapture" => "Composite (Capture)",
        "compositeSynthetic" => "Composite (Includes Generative AI)",
        other => other,
    }
    .to_string()
}

/// "MP4" for `video/mp4`; unknown types show their subtype upper-cased.
pub fn mime_name(mime: &str) -> String {
    let known = match mime.to_ascii_lowercase().as_str() {
        "video/mp4" => "MP4",
        "video/quicktime" => "QuickTime",
        "video/x-m4v" => "M4V",
        "audio/mp4" => "MPEG-4 Audio",
        "audio/mpeg" => "MP3",
        "audio/wav" | "audio/x-wav" => "WAV",
        "image/jpeg" => "JPEG",
        "image/png" => "PNG",
        "image/heic" => "HEIC",
        "image/heif" => "HEIF",
        "image/tiff" => "TIFF",
        "image/webp" => "WebP",
        "image/avif" => "AVIF",
        "image/x-adobe-dng" => "DNG",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    match mime.split_once('/') {
        Some((_, subtype)) => subtype.to_uppercase(),
        None => mime.to_string(),
    }
}

fn relationship_name(raw: &str) -> &str {
    match raw {
        "parentOf" => "source",
        "componentOf" => "component",
        "inputTo" => "input",
        other => other,
    }
}

fn training_category_name(raw: &str) -> String {
    match raw {
        "c2pa.ai_generative_training" | "cawg.ai_generative_training" => {
            "Generative AI training".to_string()
        }
        "c2pa.ai_training" | "cawg.ai_training" => "AI training".to_string(),
        "c2pa.ai_inference" | "cawg.ai_inference" => "AI inference".to_string(),
        "c2pa.data_mining" | "cawg.data_mining" => "Data mining".to_string(),
        other => action_name(other),
    }
}

fn training_use_name(raw: &str) -> &str {
    match raw {
        "allowed" => "Allowed",
        "notAllowed" => "Not allowed",
        "constrained" => "Constrained",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use amc_metadata::{C2paSignatureInfo, C2paTrainingPermission};

    fn manifest(label: &str, generator: &str, signer_org: Option<&str>) -> C2paManifest {
        C2paManifest {
            label: label.to_string(),
            claim: C2paClaim {
                claim_generator: generator.to_string(),
                claim_generator_info_name: Some(generator.to_string()),
                claim_generator_version: Some("2.1".to_string()),
                ..Default::default()
            },
            signature: C2paSignatureInfo {
                signed: true,
                signer_name: Some("Camera 7".to_string()),
                signer_organization: signer_org.map(str::to_string),
                ..Default::default()
            },
            actions: vec![C2paAction {
                action: "c2pa.created".to_string(),
                software_agent: None,
                digital_source_type: None,
                when: None,
                description: None,
            }],
            is_ai_generated: false,
            ingredients: Vec::new(),
            authors: Vec::new(),
            copyright: None,
            training_mining: Vec::new(),
            has_identity_assertion: false,
            claim_thumbnail: None,
            ingredient_thumbnail: None,
        }
    }

    #[test]
    fn shows_swift_rows_for_the_active_manifest() {
        let mut active = manifest("urn:c2pa:edit", "Editor", Some("Example Films"));
        active.claim.title = Some("Finished.mp4".to_string());
        active.claim.format = Some("video/mp4".to_string());
        active.claim.redacted_assertion_count = 1;
        active.claim.assertion_labels = vec!["c2pa.actions.v2".into(), "c2pa.ingredient.v3".into()];
        active.signature.issuer = Some("Trust Co".to_string());
        active.signature.algorithm = Some("ES256".to_string());
        active.signature.has_timestamp = true;
        active.actions = vec![
            C2paAction {
                action: "c2pa.color_adjustments".to_string(),
                software_agent: Some("Editor 3".to_string()),
                digital_source_type: Some(
                    "http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia"
                        .to_string(),
                ),
                when: None,
                description: Some("Generative fill".to_string()),
            },
            C2paAction {
                action: "c2pa.some_custom.step".to_string(),
                software_agent: None,
                digital_source_type: None,
                when: None,
                description: None,
            },
        ];
        active.ingredients = vec![
            C2paIngredient {
                title: Some("Camera.mov".to_string()),
                format: Some("video/quicktime".to_string()),
                relationship: Some("parentOf".to_string()),
            },
            C2paIngredient {
                title: None,
                format: Some("application/x-thing".to_string()),
                relationship: None,
            },
        ];
        active.authors = vec!["Ada Example".into(), "Bo Example".into()];
        active.copyright = Some("(c) 2026 Example Films".to_string());
        active.training_mining = vec![
            C2paTrainingPermission {
                category: "c2pa.ai_generative_training".to_string(),
                usage: "notAllowed".to_string(),
                constraint_info: None,
            },
            C2paTrainingPermission {
                category: "cawg.data_mining".to_string(),
                usage: "constrained".to_string(),
                constraint_info: Some("ask first".to_string()),
            },
        ];
        active.has_identity_assertion = true;
        let data = C2paData {
            manifests: vec![manifest("urn:c2pa:capture", "Camera App", None), active],
            source: "Test".to_string(),
        };

        let rows = c2pa_display_rows(&data);
        let labels: Vec<&str> = rows.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            [
                "Signed By",
                "Certificate Issuer",
                "Signed At",
                "Signature Algorithm",
                "App or Device",
                "Title",
                "Format",
                "Author",
                "Copyright",
                "Source Type",
                "Actions",
                "Ingredients",
                "AI Training and Mining",
                "Identity Assertion",
                "Redactions",
                "Edit History",
                "Active Manifest",
                "Assertions",
            ]
        );
        let value = |label: &str| rows.iter().find(|(l, _)| *l == label).unwrap().1.as_str();
        assert_eq!(value("Signed By"), "Camera 7 (Example Films)");
        assert_eq!(value("Signed At"), "Time-stamped");
        assert_eq!(value("App or Device"), "Editor 2.1");
        assert_eq!(value("Format"), "MP4 (video/mp4)");
        assert_eq!(value("Author"), "Ada Example, Bo Example");
        assert_eq!(value("Source Type"), "Edited Using Generative AI");
        assert_eq!(
            value("Actions"),
            "Color Adjustments — Editor 3 (Generative fill)\nSome Custom Step"
        );
        assert_eq!(
            value("Ingredients"),
            "Camera.mov (QuickTime, source)\nUntitled (X-THING)"
        );
        assert_eq!(
            value("AI Training and Mining"),
            "Generative AI training: Not allowed\nData mining: Constrained (ask first)"
        );
        assert_eq!(value("Redactions"), "1 assertion redacted");
        assert_eq!(
            value("Edit History"),
            "1. Camera App 2.1: Created — signed by Camera 7\n\
             2. Editor 2.1: Color Adjustments, Some Custom Step — signed by Example Films"
        );
        assert_eq!(value("Active Manifest"), "urn:c2pa:edit");
    }

    #[test]
    fn unsigned_manifests_hide_certificate_rows() {
        let mut m = manifest("urn:c2pa:one", "", None);
        m.claim.claim_generator = "make_test_images/0.33.1 c2pa-rs/0.33.1".to_string();
        m.claim.claim_generator_info_name = None;
        m.signature = C2paSignatureInfo {
            issuer: Some("ignored".to_string()),
            ..Default::default()
        };
        let data = C2paData {
            manifests: vec![m],
            source: "Test".to_string(),
        };
        let rows = c2pa_display_rows(&data);
        assert_eq!(rows[0], ("Signed By", "Not signed".to_string()));
        assert!(!rows.iter().any(|(l, _)| *l == "Certificate Issuer"));
        // A lone manifest has no edit history, and a v1 generator string is the app name.
        assert!(!rows.iter().any(|(l, _)| *l == "Edit History"));
        assert_eq!(
            c2pa_display_value(&data, C2paDisplayField::App).as_deref(),
            Some("make_test_images/0.33.1 c2pa-rs/0.33.1")
        );
        assert_eq!(
            c2pa_display_value(&data, C2paDisplayField::ClaimGenerator),
            None
        );
    }

    #[test]
    fn claim_generator_row_shows_only_when_it_adds_something() {
        let mut m = manifest("urn:c2pa:one", "Adobe Photoshop", None);
        let data = |m: &C2paManifest| C2paData {
            manifests: vec![m.clone()],
            source: "Test".to_string(),
        };
        assert_eq!(
            c2pa_display_value(&data(&m), C2paDisplayField::ClaimGenerator),
            None
        );
        m.claim.claim_generator = "Adobe_Photoshop/25.0 adobe_c2pa/0.7.6".to_string();
        assert_eq!(
            c2pa_display_value(&data(&m), C2paDisplayField::ClaimGenerator).as_deref(),
            Some("Adobe_Photoshop/25.0 adobe_c2pa/0.7.6")
        );
    }

    #[test]
    fn names_unknown_vocabulary_like_swift() {
        assert_eq!(action_name("c2pa.edited.metadata"), "Edited Metadata");
        assert_eq!(
            action_name("com.example.AI_upscale"),
            "Com Example Ai Upscale"
        );
        assert_eq!(digital_source_type_name("someNewType"), "someNewType");
        assert_eq!(mime_name("IMAGE/JPEG"), "JPEG");
        assert_eq!(mime_name("odd"), "odd");
        assert_eq!(training_category_name("c2pa.custom_use"), "Custom Use");
    }
}
