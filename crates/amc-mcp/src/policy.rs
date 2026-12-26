use amc_core::{AppSettings, ExportPreset, OutputDestinationSettings, OutputSubfolderMode};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn normalize_policy_path(path: &Path) -> Result<PathBuf, String> {
    normalize_policy_path_depth(path, 0)
}

fn normalize_policy_path_depth(path: &Path, depth: usize) -> Result<PathBuf, String> {
    const MAX_SYMLINK_DEPTH: usize = 40;
    if depth >= MAX_SYMLINK_DEPTH {
        return Err(format!(
            "Access denied: symlink depth limit ({MAX_SYMLINK_DEPTH}) exceeded while resolving `{}`",
            path.display()
        ));
    }
    // Always canonicalize existing paths directly first so symlinks are resolved BEFORE `..`
    // (matching the OS kernel and preventing `/approved/symlink/../secret` sandbox escapes).
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Ok(canon);
    }
    // For non-existent paths (including dangling symlinks whose target does not exist yet),
    // walk components left-to-right resolving both existing prefixes AND dangling symlinks
    // BEFORE applying `..` so the policy matches OS kernel `O_CREAT` resolution.
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(p) => cur.push(p.as_os_str()),
            std::path::Component::RootDir => cur.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                }
                cur.pop();
            }
            std::path::Component::Normal(part) => {
                let parent = cur.clone();
                cur.push(part);
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                } else if let Ok(meta) = std::fs::symlink_metadata(&cur)
                    && meta.file_type().is_symlink()
                {
                    let target = std::fs::read_link(&cur).map_err(|e| {
                        format!(
                            "Access denied: failed to resolve symlink `{}`: {e}",
                            cur.display()
                        )
                    })?;
                    let resolved_target = if target.is_absolute() {
                        target
                    } else {
                        parent.join(target)
                    };
                    cur = normalize_policy_path_depth(&resolved_target, depth + 1)?;
                }
            }
        }
    }
    Ok(cur)
}

fn has_uri_scheme(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    // Allow Windows drive letters like `C:\` or `C:/`.
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return false;
    }
    if let Some(colon) = raw.find(':')
        && colon > 0
    {
        let scheme = &raw[..colon];
        if scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return true;
        }
    }
    false
}

/// Rejects malformed or injection-prone raw MCP filesystem path strings (URI/protocol schemes
/// such as `file://`, `http://`, `concat:`, NUL bytes, leading `-` flags, or leading/trailing
/// whitespace that would desync validation from handler execution).
pub(crate) fn validate_and_normalize_mcp_path(raw: &str, key: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(format!("Invalid empty path for `{key}`"));
    }
    if raw != raw.trim() {
        return Err(format!(
            "Invalid path for `{key}`: leading or trailing whitespace is not allowed"
        ));
    }
    if raw.contains('\0') {
        return Err(format!("Invalid path for `{key}`: NUL byte not allowed"));
    }
    if raw.starts_with('-') {
        return Err(format!(
            "Invalid path for `{key}`: leading '-' is not allowed (pass an absolute filesystem path)"
        ));
    }
    if has_uri_scheme(raw) {
        return Err(format!(
            "Access denied: protocol/URI paths are not allowed for `{key}` (`{raw}`)"
        ));
    }
    normalize_policy_path(Path::new(raw))
}

pub(crate) fn mcp_write_roots(
    settings: &AppSettings,
    include_download_dir: bool,
) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::with_capacity(settings.mcp_approved_folders.len() + 2);
    for p in &settings.mcp_approved_folders {
        roots.push(normalize_policy_path(p)?);
    }
    roots.push(normalize_policy_path(&settings.output_dir)?);
    if include_download_dir {
        roots.push(normalize_policy_path(&settings.download_dir)?);
    }
    Ok(roots)
}

pub(crate) fn ensure_mcp_read_target_allowed(
    path: &Path,
    settings: &AppSettings,
) -> Result<(), String> {
    if settings.mcp_approved_folders.is_empty() {
        return Err(
            "Access denied: no approved MCP folders are configured. Add approved folders in Settings -> Agent / MCP."
                .to_string(),
        );
    }
    let norm = normalize_policy_path(path)?;
    let mut approved_roots = Vec::with_capacity(settings.mcp_approved_folders.len());
    for p in &settings.mcp_approved_folders {
        approved_roots.push(normalize_policy_path(p)?);
    }
    if approved_roots.iter().any(|root| norm.starts_with(root)) {
        Ok(())
    } else {
        Err(format!(
            "Access denied: derived read target `{}` resolves outside approved MCP source folders.",
            path.display()
        ))
    }
}

pub(crate) fn ensure_mcp_write_target_allowed(
    path: &Path,
    settings: &AppSettings,
) -> Result<(), String> {
    if settings.mcp_approved_folders.is_empty() {
        return Err(
            "Access denied: no approved MCP folders are configured. Add approved folders in Settings -> Agent / MCP."
                .to_string(),
        );
    }
    let norm = normalize_policy_path(path)?;
    let write_roots = mcp_write_roots(settings, false)?;
    if write_roots.iter().any(|root| norm.starts_with(root)) {
        Ok(())
    } else {
        Err(format!(
            "Access denied: derived write target `{}` resolves outside approved MCP folders and configured output folder.",
            path.display()
        ))
    }
}

pub(crate) fn effective_mcp_default_preset(settings: &AppSettings) -> ExportPreset {
    if is_agent_exposed_preset(settings.default_preset) {
        settings.default_preset
    } else {
        ExportPreset::H264
    }
}

pub(crate) fn is_agent_exposed_preset(preset: ExportPreset) -> bool {
    !matches!(
        preset,
        ExportPreset::LosslessFfv1
            | ExportPreset::Custom1
            | ExportPreset::Custom2
            | ExportPreset::Custom3
            | ExportPreset::Custom4
            | ExportPreset::Custom5
            | ExportPreset::Custom6
            | ExportPreset::Custom7
            | ExportPreset::Custom8
            | ExportPreset::Custom9
            | ExportPreset::Custom10
    )
}

pub(crate) fn enforce_mcp_approved_folders(
    tool_name: &str,
    args: &Value,
    settings: &AppSettings,
) -> Result<Value, String> {
    if tool_name == "get_app_status" {
        return Ok(args.clone());
    }

    const READ_PATH_KEYS: &[&str] = &[
        "path",
        "input",
        "input_path",
        "video_path",
        "reference_path",
        "distorted_path",
        "path_a",
        "path_b",
        "directory",
        "card_root",
        "local_path",
        "srt_path",
        "subtitle_path",
        "replacement_audio_path",
        "lut_path",
        "diarization_path",
        "model_path",
        "wav2vec2_model_dir",
        "model_dir",
        "folder",
    ];

    const WRITE_PATH_KEYS: &[&str] = &[
        "output_dir",
        "output_path",
        "output_srt",
        "output_file",
        "destination_path",
        "package_dir",
    ];

    let mut sanitized = args.clone();
    let mut read_paths: Vec<(String, PathBuf)> = Vec::new();
    let mut write_paths: Vec<(String, PathBuf)> = Vec::new();

    if let Some(obj) = sanitized.as_object_mut() {
        for key in READ_PATH_KEYS {
            if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::to_string) {
                let norm = validate_and_normalize_mcp_path(&s, key)?;
                obj.insert(
                    (*key).to_string(),
                    Value::String(norm.to_string_lossy().into_owned()),
                );
                read_paths.push((s, norm));
            }
        }
        for key in WRITE_PATH_KEYS {
            if let Some(s) = obj.get(*key).and_then(Value::as_str).map(str::to_string) {
                let norm = validate_and_normalize_mcp_path(&s, key)?;
                obj.insert(
                    (*key).to_string(),
                    Value::String(norm.to_string_lossy().into_owned()),
                );
                write_paths.push((s, norm));
            }
        }
        if let Some(inputs) = obj.get_mut("inputs").and_then(Value::as_array_mut) {
            for item in inputs.iter_mut() {
                if let Some(s) = item.as_str().map(str::to_string) {
                    let norm = validate_and_normalize_mcp_path(&s, "inputs[]")?;
                    *item = Value::String(norm.to_string_lossy().into_owned());
                    read_paths.push((s, norm));
                } else if let Some(s) = item.get("path").and_then(Value::as_str).map(str::to_string)
                {
                    let norm = validate_and_normalize_mcp_path(&s, "inputs[].path")?;
                    if let Some(map) = item.as_object_mut() {
                        map.insert(
                            "path".to_string(),
                            Value::String(norm.to_string_lossy().into_owned()),
                        );
                    }
                    read_paths.push((s, norm));
                }
            }
        }
        // Nested subtitle track paths (`embed_subtitles` `tracks[*].srt_path`)
        if let Some(tracks) = obj.get_mut("tracks").and_then(Value::as_array_mut) {
            for track in tracks.iter_mut() {
                if let Some(tmap) = track.as_object_mut() {
                    for key in ["srt_path", "path", "subtitle_path"] {
                        if let Some(s) = tmap.get(key).and_then(Value::as_str).map(str::to_string) {
                            let norm = validate_and_normalize_mcp_path(&s, key)?;
                            tmap.insert(
                                key.to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                            read_paths.push((s, norm));
                        }
                    }
                }
            }
        }
        // Nested external subtitle paths inside `subtitle_routing.tracks[*].source`
        if let Some(routing) = obj.get_mut("subtitle_routing")
            && let Some(tracks) = routing.get_mut("tracks").and_then(Value::as_array_mut)
        {
            for track in tracks.iter_mut() {
                if let Some(src) = track.get_mut("source") {
                    if let Some(ef) = src.get_mut("ExternalFile")
                        && let Some(s) = ef.get("path").and_then(Value::as_str).map(str::to_string)
                    {
                        let norm = validate_and_normalize_mcp_path(
                            &s,
                            "subtitle_routing.ExternalFile.path",
                        )?;
                        if let Some(ef_map) = ef.as_object_mut() {
                            ef_map.insert(
                                "path".to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                        }
                        read_paths.push((s, norm));
                    }
                    if let Some(s) = src.get("path").and_then(Value::as_str).map(str::to_string) {
                        let norm =
                            validate_and_normalize_mcp_path(&s, "subtitle_routing.source.path")?;
                        if let Some(src_map) = src.as_object_mut() {
                            src_map.insert(
                                "path".to_string(),
                                Value::String(norm.to_string_lossy().into_owned()),
                            );
                        }
                        read_paths.push((s, norm));
                    }
                }
            }
        }
    }

    let uses_implicit_dir = matches!(
        tool_name,
        "list_media" | "download_url" | "cleanup_old_outputs"
    );
    if read_paths.is_empty() && write_paths.is_empty() && !uses_implicit_dir {
        return Ok(sanitized);
    }

    if settings.mcp_approved_folders.is_empty() {
        return Err(
            "Access denied: no approved MCP folders are configured. Add approved folders in Settings -> Agent / MCP."
                .to_string(),
        );
    }

    if tool_name == "cleanup_old_outputs" && write_paths.is_empty() {
        let norm = normalize_policy_path(&settings.output_dir)?;
        write_paths.push((settings.output_dir.to_string_lossy().into_owned(), norm));
    }
    if tool_name == "download_url" && write_paths.is_empty() {
        let norm = normalize_policy_path(&settings.download_dir)?;
        write_paths.push((settings.download_dir.to_string_lossy().into_owned(), norm));
    }

    let mut approved_roots = Vec::with_capacity(settings.mcp_approved_folders.len());
    for p in &settings.mcp_approved_folders {
        approved_roots.push(normalize_policy_path(p)?);
    }
    let write_roots = mcp_write_roots(settings, tool_name == "download_url")?;

    for (raw, norm) in read_paths {
        let permitted = approved_roots.iter().any(|root| norm.starts_with(root));
        if !permitted {
            return Err(format!(
                "Access denied: `{raw}` is outside the approved MCP source folders configured in Settings -> Agent / MCP."
            ));
        }
    }
    for (raw, norm) in write_paths {
        let permitted = write_roots.iter().any(|root| norm.starts_with(root));
        if !permitted {
            return Err(format!(
                "Access denied: write target `{raw}` is outside approved MCP folders and configured output folder."
            ));
        }
    }
    Ok(sanitized)
}

pub(crate) fn resolve_mcp_output_dir(
    args: &Value,
    input_path: &Path,
    preset: ExportPreset,
    settings: &AppSettings,
) -> Result<PathBuf, String> {
    let resolved = if let Some(dir) = args.get("output_dir").and_then(Value::as_str) {
        PathBuf::from(dir)
    } else if let Some(save_next) = args.get("save_next_to_original").and_then(Value::as_bool) {
        let subfolder = args
            .get("subfolder")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let dest = OutputDestinationSettings {
            save_next_to_original: save_next,
            use_subfolder: subfolder.is_some(),
            subfolder_mode: OutputSubfolderMode::CustomName,
            custom_subfolder_name: subfolder.unwrap_or("Converted").to_string(),
        };
        let suffix = preset.file_suffix(&settings.preset_options);
        dest.resolve_dir_for_source(input_path, &settings.output_dir, &suffix)
    } else {
        settings.resolved_output_dir_for(input_path, preset)
    };
    if !settings.mcp_approved_folders.is_empty() {
        let write_roots = mcp_write_roots(settings, false)?;
        let norm = normalize_policy_path(&resolved)?;
        if !write_roots.iter().any(|root| norm.starts_with(root)) {
            return Err(format!(
                "Access denied: resolved output directory `{}` is outside approved MCP folders and configured output folder.",
                resolved.display()
            ));
        }
    }
    Ok(resolved)
}
