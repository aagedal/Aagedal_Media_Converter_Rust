//! Installs the per-language word aligners (Swift `WordAlignerModelManager`). Each lives in
//! `<aligners dir>/<id>/` with its HuggingFace files and an `aligner.json` recording which
//! weights it holds.

use crate::converter::CancelFlag;
use crate::tool_download::{ToolDownloadError, download_to, sha256_hex};
use crate::wav2vec2::is_valid_wav2vec2_model_dir;
use amc_core::word_aligners::{WORD_ALIGNER_FILES, WORD_ALIGNER_MODELS, WordAlignerModel};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const MANIFEST: &str = "aligner.json";

#[derive(Debug, Serialize, Deserialize)]
struct AlignerManifest {
    id: String,
    weights_sha256: String,
}

/// `<data dir>/aligners`, or `AMC_WORD_ALIGNERS_DIR`.
pub fn word_aligners_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("AMC_WORD_ALIGNERS_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
        .map(|d| d.data_local_dir().join("aligners"))
        .unwrap_or_else(|| std::env::temp_dir().join("amc-aligners"))
}

pub fn word_aligner_dir(model: &WordAlignerModel) -> PathBuf {
    word_aligners_dir().join(model.id)
}

/// Installed with the weights the catalog names.
pub fn is_word_aligner_installed(model: &WordAlignerModel) -> bool {
    let dir = word_aligner_dir(model);
    is_valid_wav2vec2_model_dir(&dir)
        && fs::read_to_string(dir.join(MANIFEST))
            .ok()
            .and_then(|raw| serde_json::from_str::<AlignerManifest>(&raw).ok())
            .is_some_and(|m| m.id == model.id && m.weights_sha256 == model.weights_sha256)
}

/// The installed aligner for a Whisper language code, if any.
pub fn installed_word_aligner_for_language(language: &str) -> Option<PathBuf> {
    let model = WordAlignerModel::for_language(language)?;
    is_word_aligner_installed(model).then(|| word_aligner_dir(model))
}

pub fn installed_word_aligners() -> Vec<&'static WordAlignerModel> {
    WORD_ALIGNER_MODELS
        .iter()
        .filter(|m| is_word_aligner_installed(m))
        .collect()
}

fn staging_dir(model: &WordAlignerModel) -> std::io::Result<PathBuf> {
    let dir = word_aligners_dir().join(format!(
        ".{}.staging-{}",
        model.id,
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Writes the manifest and moves a complete staging folder into place.
fn publish(model: &WordAlignerModel, staging: &Path) -> std::io::Result<()> {
    let manifest = AlignerManifest {
        id: model.id.to_string(),
        weights_sha256: model.weights_sha256.to_string(),
    };
    fs::write(
        staging.join(MANIFEST),
        serde_json::to_string_pretty(&manifest).map_err(std::io::Error::other)?,
    )?;
    let dir = word_aligner_dir(model);
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::rename(staging, dir)
}

/// Downloads `model` from HuggingFace at its pinned revision and checks the weights against
/// the catalog's SHA-256. `on_progress` gets the fraction done.
pub fn download_word_aligner(
    model: &WordAlignerModel,
    cancel: CancelFlag,
    mut on_progress: impl FnMut(f64),
) -> Result<(), ToolDownloadError> {
    let name = model.display_name;
    let staging = staging_dir(model)?;
    let result = (|| {
        let total = model.weights_bytes.max(1) as f64;
        for file in WORD_ALIGNER_FILES {
            let dest = staging.join(file);
            let weights = file == "model.safetensors";
            download_to(name, &model.file_url(file), &dest, &cancel, |bytes| {
                if weights {
                    on_progress((bytes as f64 / total).clamp(0.0, 0.98));
                }
            })?;
        }
        if sha256_hex(&staging.join("model.safetensors"))? != model.weights_sha256 {
            return Err(ToolDownloadError::DownloadFailed {
                tool: name,
                detail: "the weights don't match their published checksum".into(),
            });
        }
        publish(model, &staging)?;
        on_progress(1.0);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Installs an aligner from a folder holding its HuggingFace files (Swift "Install from
/// File…"). The weights must be one of the catalog's, identified by checksum.
pub fn install_word_aligner_from_folder(
    folder: &Path,
) -> Result<&'static WordAlignerModel, String> {
    if WORD_ALIGNER_FILES.iter().any(|f| !folder.join(f).is_file()) {
        return Err(
            "The folder needs config.json, vocab.json and model.safetensors from a HuggingFace wav2vec2 aligner."
                .into(),
        );
    }
    let sha = sha256_hex(&folder.join("model.safetensors")).map_err(|e| e.to_string())?;
    let model = WORD_ALIGNER_MODELS
        .iter()
        .find(|m| m.weights_sha256 == sha)
        .ok_or_else(|| "These weights aren't one of the app's word aligners.".to_string())?;
    let staging = staging_dir(model).map_err(|e| e.to_string())?;
    let result = WORD_ALIGNER_FILES
        .iter()
        .try_for_each(|f| fs::copy(folder.join(f), staging.join(f)).map(|_| ()))
        .and_then(|()| publish(model, &staging));
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(err.to_string());
    }
    Ok(model)
}

pub fn delete_word_aligner(model: &WordAlignerModel) -> std::io::Result<()> {
    let dir = word_aligner_dir(model);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn rejects_folders_that_are_not_catalog_aligners() {
        let dir = tempfile::tempdir().unwrap();
        let err = install_word_aligner_from_folder(dir.path()).unwrap_err();
        assert!(err.contains("config.json"), "{err}");

        for file in WORD_ALIGNER_FILES {
            fs::write(dir.path().join(file), b"{}").unwrap();
        }
        let err = install_word_aligner_from_folder(dir.path()).unwrap_err();
        assert!(err.contains("aren't one of the app's"), "{err}");
    }

    /// Downloads the English aligner and aligns a speech clip. Run with
    /// `AMC_WORD_ALIGNERS_DIR=<scratch dir>` and `AMC_ALIGNER_SAMPLE_WAV=<clip of "ask not
    /// what your country can do for you">`.
    #[test]
    #[ignore = "downloads 378 MB from HuggingFace"]
    fn downloads_and_aligns_with_the_english_aligner() {
        let sample = PathBuf::from(std::env::var_os("AMC_ALIGNER_SAMPLE_WAV").unwrap());
        assert!(std::env::var_os("AMC_WORD_ALIGNERS_DIR").is_some());
        let model = WordAlignerModel::find("en-base-960h").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut last = 0.0;
        download_word_aligner(model, cancel.clone(), |f| last = f).unwrap();
        assert_eq!(last, 1.0);
        assert!(is_word_aligner_installed(model));
        let dir = installed_word_aligner_for_language("en").unwrap();

        let ffmpeg = crate::binaries::MediaBinaries::discover().ffmpeg.unwrap();
        let text = "Ask not what your country can do for you.";
        let mut segments = vec![amc_core::transcription::TranscriptSegment {
            index: 1,
            start_secs: 0.0,
            end_secs: 4.7,
            text: text.into(),
            words: Vec::new(),
        }];
        let aligned = crate::wav2vec2::align_segments_with_wav2vec2(
            &ffmpeg,
            &dir,
            &sample,
            &mut segments,
            cancel,
            |_, _| {},
        )
        .unwrap();
        let words = &segments[0].words;
        for w in words {
            eprintln!("{:>8} {:.2}–{:.2}", w.word, w.start_secs, w.end_secs);
        }
        assert_eq!(aligned, 9);
        assert!(
            words
                .windows(2)
                .all(|p| p[0].end_secs <= p[1].start_secs + 1e-6)
        );
        assert!(
            words
                .iter()
                .all(|w| w.start_secs < w.end_secs && w.end_secs <= 4.75)
        );
    }
}
