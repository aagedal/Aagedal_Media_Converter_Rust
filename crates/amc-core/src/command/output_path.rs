use crate::filename::{
    DEFAULT_FILENAME_TEMPLATE, FileNameProcessingSettings, render_filename_stem_full,
};
use crate::preset::{ExportPreset, PresetOptions};
use std::path::{Path, PathBuf};

/// Computes the target output path for `source` in `output_dir` using the default template.
pub fn resolve_output_path(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    custom_stem: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_template(
        source,
        output_dir,
        preset,
        options,
        DEFAULT_FILENAME_TEMPLATE,
        custom_stem,
        overwrite,
    )
}

/// Computes the target output path using a configurable filename template (`{name}{suffix}`).
pub fn resolve_output_path_with_template(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_comment(
        source,
        output_dir,
        preset,
        options,
        filename_template,
        custom_stem,
        None,
        overwrite,
    )
}

/// Computes the target output path using a configurable filename template including `{comment}`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_output_path_with_comment(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    comment: Option<&str>,
    overwrite: bool,
) -> PathBuf {
    resolve_output_path_with_processing(
        source,
        output_dir,
        preset,
        options,
        filename_template,
        custom_stem,
        comment,
        None,
        None,
        &FileNameProcessingSettings::default(),
        overwrite,
    )
}

/// Computes the target output path applying full Swift 4.8 filename processing rules
/// (space/Scandinavian/special-char sanitization, preset suffix toggle, `{counter}`, `{framerate}`).
#[allow(clippy::too_many_arguments)]
pub fn resolve_output_path_with_processing(
    source: &Path,
    output_dir: &Path,
    preset: ExportPreset,
    options: &PresetOptions,
    filename_template: &str,
    custom_stem: Option<&str>,
    comment: Option<&str>,
    framerate: Option<&str>,
    counter: Option<u64>,
    processing: &FileNameProcessingSettings,
    overwrite: bool,
) -> PathBuf {
    let stem = custom_stem
        .and_then(crate::filename::sanitize_output_stem)
        .unwrap_or_else(|| {
            let base = source
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let suffix = preset.file_suffix(options);
            let preset_tag = suffix.trim_start_matches('_');
            let res_label = options.effective_resolution_label(preset);
            render_filename_stem_full(
                filename_template,
                base,
                &suffix,
                preset_tag,
                res_label.as_deref(),
                framerate,
                comment,
                counter,
                processing,
            )
        });

    let ext = preset.output_extension(options, Some(source));
    let is_dir_preset = matches!(
        preset,
        ExportPreset::Dcp | ExportPreset::Imf | ExportPreset::ImageSequence
    );
    let candidate = output_dir.join(format!("{stem}.{ext}"));
    let collision_path = |p: &Path| -> PathBuf {
        if is_dir_preset {
            p.with_extension("")
        } else {
            p.to_path_buf()
        }
    };

    // Never allow outputting directly onto the source file path, even when overwrite is enabled.
    let candidate_target = collision_path(&candidate);
    if candidate != source && candidate_target != source && (overwrite || !candidate_target.exists())
    {
        return candidate;
    }

    for n in 1..10_000u32 {
        let numbered = output_dir.join(format!("{stem}_{n}.{ext}"));
        let numbered_target = collision_path(&numbered);
        if numbered != source && numbered_target != source && !numbered_target.exists() {
            return numbered;
        }
    }
    candidate
}
