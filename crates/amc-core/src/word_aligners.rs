//! Downloadable per-language word aligners (Swift `WordAlignerModel`): wav2vec2 CTC models
//! that re-time Whisper's words. Swift ships Core ML conversions; here they are the original
//! HuggingFace checkpoints at pinned revisions, which the Candle aligner loads directly.

/// One downloadable aligner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordAlignerModel {
    /// Same ids as Swift.
    pub id: &'static str,
    pub display_name: &'static str,
    /// Whisper language codes the model aligns.
    pub languages: &'static [&'static str],
    pub repository: &'static str,
    /// Pinned commit, so a download is always the same files.
    pub revision: &'static str,
    pub license: &'static str,
    /// SHA-256 of `model.safetensors` at `revision`.
    pub weights_sha256: &'static str,
    pub weights_bytes: u64,
}

/// Files an aligner needs, all from the same revision.
pub const WORD_ALIGNER_FILES: [&str; 3] = ["config.json", "vocab.json", "model.safetensors"];

impl WordAlignerModel {
    pub fn file_url(&self, file: &str) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{file}",
            self.repository, self.revision
        )
    }

    pub fn source_url(&self) -> String {
        format!("https://huggingface.co/{}", self.repository)
    }

    pub fn find(id: &str) -> Option<&'static WordAlignerModel> {
        WORD_ALIGNER_MODELS.iter().find(|m| m.id == id)
    }

    /// The aligner for a Whisper language code (`nb`, `no-NO`, `pt_BR` …), if there is one.
    pub fn for_language(language: &str) -> Option<&'static WordAlignerModel> {
        let code = normalized_language(language)?;
        WORD_ALIGNER_MODELS
            .iter()
            .find(|m| m.languages.contains(&code.as_str()))
    }
}

/// Lower-case base language code: `nb-NO` → `nb`, `auto` → none.
fn normalized_language(language: &str) -> Option<String> {
    let base = language
        .trim()
        .split(['-', '_'])
        .next()?
        .to_ascii_lowercase();
    (!base.is_empty() && base != "auto").then_some(base)
}

pub const WORD_ALIGNER_MODELS: &[WordAlignerModel] = &[
    WordAlignerModel {
        id: "nb-bokmaal-300m",
        display_name: "Norwegian Bokmål (NbAiLab wav2vec2 300M)",
        languages: &["no", "nb"],
        repository: "NbAiLab/nb-wav2vec2-300m-bokmaal-v2",
        revision: "640997a0253512e054d4ce15b8599a511d0cf001",
        license: "Apache-2.0",
        weights_sha256: "504e1693c9564a7946edb1c3d3f6d56530367fce4d7dd023c3c240c8c28fef87",
        weights_bytes: 1_261_950_932,
    },
    WordAlignerModel {
        id: "nn-nynorsk-300m",
        display_name: "Norwegian Nynorsk (NbAiLab wav2vec2 300M)",
        languages: &["nn"],
        repository: "NbAiLab/nb-wav2vec2-300m-nynorsk",
        revision: "6dc09e6169fc24660aeb2de6e72f6a2f8ed288b2",
        license: "Apache-2.0",
        weights_sha256: "54f27a936f80524c904104cf39165f5af627a30eef16ccbb90caf4eb21d5beb2",
        weights_bytes: 1_261_946_832,
    },
    WordAlignerModel {
        id: "sv-voxrex-large",
        display_name: "Swedish (KBLab VoxRex wav2vec2)",
        languages: &["sv"],
        repository: "KBLab/wav2vec2-large-voxrex-swedish",
        revision: "ca70e31c06a2617bf7fe3b4fb5d387d2b19b2983",
        license: "CC0-1.0",
        weights_sha256: "d09f24c48fdb07865246e3cf06fc47c881ce911f02a6983bce70595ba417e02b",
        weights_bytes: 1_261_996_032,
    },
    WordAlignerModel {
        id: "en-base-960h",
        display_name: "English (wav2vec2 base 960h)",
        languages: &["en"],
        repository: "facebook/wav2vec2-base-960h",
        revision: "22aad52d435eb6dbaf354bdad9b0da84ce7d6156",
        license: "Apache-2.0",
        weights_sha256: "8aa76ab2243c81747a1f832954586bc566090c83a0ac167df6f31f0fa917d74a",
        weights_bytes: 377_607_901,
    },
    // The XLSR-53 fine-tunes publish safetensors only in their conversion commits.
    WordAlignerModel {
        id: "de-xlsr53-large",
        display_name: "German (wav2vec2 XLSR-53 large)",
        languages: &["de"],
        repository: "jonatasgrosman/wav2vec2-large-xlsr-53-german",
        revision: "d34ccf41b3e37252e6cfac0e53bb1727dc0524bb",
        license: "Apache-2.0",
        weights_sha256: "ae20798f5d1c708a5d144c397fb417a960d49c88c89cd2efaf937e3b0873a363",
        weights_bytes: 1_261_963_232,
    },
    WordAlignerModel {
        id: "es-xlsr53-large",
        display_name: "Spanish (wav2vec2 XLSR-53 large)",
        languages: &["es"],
        repository: "jonatasgrosman/wav2vec2-large-xlsr-53-spanish",
        revision: "80106547eee5065e01618d6588c22c256e8d0e70",
        license: "Apache-2.0",
        weights_sha256: "89a23a747328eeef7b8a857c45e54dfbad0833965a01c0734512da45c8259f69",
        weights_bytes: 1_261_975_532,
    },
    WordAlignerModel {
        id: "fr-xlsr53-large",
        display_name: "French (wav2vec2 XLSR-53 large)",
        languages: &["fr"],
        repository: "jonatasgrosman/wav2vec2-large-xlsr-53-french",
        revision: "70db24a266633ffcc8edce4e72f3a5cb69d602d6",
        license: "Apache-2.0",
        weights_sha256: "1f98467eec9046809bb3a9e91241872f4891affcbbfb92b97acb1d6326f167d9",
        weights_bytes: 1_262_049_332,
    },
    WordAlignerModel {
        id: "it-xlsr53-large",
        display_name: "Italian (wav2vec2 XLSR-53 large)",
        languages: &["it"],
        repository: "jonatasgrosman/wav2vec2-large-xlsr-53-italian",
        revision: "de6aed5a086b6713798c76a93bc53c73ca1e02b6",
        license: "Apache-2.0",
        weights_sha256: "775e0eb418da3cba91a0ba3b499b22448b784c604c571bfeefe2c2a73c6bd6f5",
        weights_bytes: 1_261_987_832,
    },
    WordAlignerModel {
        id: "pt-xlsr53-large",
        display_name: "Portuguese (wav2vec2 XLSR-53 large)",
        languages: &["pt"],
        repository: "jonatasgrosman/wav2vec2-large-xlsr-53-portuguese",
        revision: "fc5de7b7c6c8972dc9fb72242eba23c0ef97ed85",
        license: "Apache-2.0",
        weights_sha256: "04129275209bf754d29dff89aa622dc9cd718e999d2a0239a8058c80d40937bb",
        weights_bytes: 1_261_996_032,
    },
];

/// The language a finished transcript is in: English when translating, else the requested
/// language, else the one Whisper detected.
pub fn transcript_language(
    requested: &str,
    translate_to_english: bool,
    detected: Option<&str>,
) -> Option<String> {
    if translate_to_english {
        return Some("en".to_string());
    }
    normalized_language(requested).or_else(|| detected.and_then(normalized_language))
}

/// Reads whisper.cpp's "auto-detected language: nb (p = 0.97)" log line, or Python Whisper's
/// "Detected language: Norwegian".
pub fn parse_detected_language(line: &str) -> Option<String> {
    if let Some(rest) = line.split("auto-detected language:").nth(1) {
        return normalized_language(rest.split_whitespace().next()?);
    }
    let name = line.split("Detected language:").nth(1)?.trim();
    crate::transcription::WHISPER_LANGUAGES
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .and_then(|(code, _)| normalized_language(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_aligners_by_whisper_language() {
        assert_eq!(
            WordAlignerModel::for_language("no").unwrap().id,
            "nb-bokmaal-300m"
        );
        assert_eq!(
            WordAlignerModel::for_language("nb-NO").unwrap().id,
            "nb-bokmaal-300m"
        );
        assert_eq!(
            WordAlignerModel::for_language("NN").unwrap().id,
            "nn-nynorsk-300m"
        );
        assert_eq!(
            WordAlignerModel::for_language("pt_BR").unwrap().id,
            "pt-xlsr53-large"
        );
        assert!(WordAlignerModel::for_language("ja").is_none());
        assert!(WordAlignerModel::for_language("auto").is_none());
        assert!(
            WORD_ALIGNER_MODELS
                .iter()
                .all(|m| m.weights_sha256.len() == 64 && m.revision.len() == 40)
        );
        assert_eq!(
            WordAlignerModel::find("en-base-960h")
                .unwrap()
                .file_url("vocab.json"),
            "https://huggingface.co/facebook/wav2vec2-base-960h/resolve/22aad52d435eb6dbaf354bdad9b0da84ce7d6156/vocab.json"
        );
    }

    #[test]
    fn works_out_the_transcript_language() {
        assert_eq!(
            transcript_language("sv", false, Some("no")).as_deref(),
            Some("sv")
        );
        assert_eq!(
            transcript_language("auto", false, Some("no")).as_deref(),
            Some("no")
        );
        assert_eq!(
            transcript_language("auto", true, Some("no")).as_deref(),
            Some("en")
        );
        assert_eq!(transcript_language("", false, None), None);
        assert_eq!(
            parse_detected_language(
                "whisper_full_with_state: auto-detected language: nb (p = 0.971)"
            )
            .as_deref(),
            Some("nb")
        );
        assert_eq!(
            parse_detected_language("Detected language: Swedish").as_deref(),
            Some("sv")
        );
        assert_eq!(parse_detected_language("whisper_init: loading model"), None);
    }
}
