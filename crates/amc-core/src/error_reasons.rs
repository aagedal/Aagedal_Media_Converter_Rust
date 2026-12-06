//! User-facing error reason extraction for FFmpeg, AV2 (`avmenc`/`avmdec`),
//! and broadcast/cinema wrapper tools (`bmxtranswrap`, `asdcp-wrap`), ported from
//! Swift `FFMPEGConverter+ErrorReasons.swift`.

/// Truncates a diagnostic message cleanly on a UTF-8 char boundary.
pub fn truncate_for_display(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}…")
}

/// Strips FFmpeg internal hex pointer prefixes like `[libx264 @ 0x7f8a1234]` into
/// `[libx264] <message>` so queue cards stay readable while keeping the component name.
pub fn clean_ffmpeg_error_message(message: &str) -> String {
    let trimmed = message.trim();
    let Some(rest) = trimmed.strip_prefix('[') else {
        return trimmed.to_string();
    };
    let Some(close_idx) = rest.find(']') else {
        return trimmed.to_string();
    };
    let bracket_content = &rest[..close_idx];
    let remainder = rest[close_idx + 1..].trim();

    if let Some(at_idx) = bracket_content.find(" @ 0x") {
        let component = bracket_content[..at_idx].trim();
        if remainder.is_empty() {
            return format!("[{component}] (no details)");
        }
        return format!("[{component}] {remainder}");
    }

    trimmed.to_string()
}

/// Extracts a concise, actionable error reason from FFmpeg stderr output.
pub fn extract_ffmpeg_error_reason(stderr: &str, exit_code: Option<i32>) -> String {
    let mut last_internal_error: Option<&str> = None;

    for raw_line in stderr.lines().rev() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        let is_high_level = line.contains("No such file or directory")
            || line.contains("Permission denied")
            || line.contains("No space left on device")
            || line.contains("Invalid data found")
            || (line.contains("Decoder") && line.contains("not found"))
            || (line.contains("Encoder") && line.contains("not found"))
            || line.contains("Unknown encoder")
            || line.contains("Unknown decoder")
            || (line.contains("Codec") && line.contains("not"))
            || line.contains("does not support")
            || line.contains("Invalid argument")
            || (line.contains("Error") && !line.starts_with("frame="))
            || line.contains("Cannot")
            || line.contains("Could not")
            || line.contains("Impossible")
            || line.contains("not found")
            || line.contains("Unrecognized option")
            || line.contains("already exists. Overwrite")
            || (line.contains("Discarded") && line.contains("exceeded"))
            || line.contains("Conversion failed")
            || line.contains("Failed to")
            || line.contains("Unable to")
            || line.contains("Unsupported")
            || line.contains("Too many packets buffered")
            || line.contains("Output file is empty")
            || line.contains("width not divisible by")
            || line.contains("height not divisible by");

        if is_high_level {
            return truncate_for_display(&clean_ffmpeg_error_message(line), 150);
        }

        if last_internal_error.is_none() && line.starts_with('[') && line.contains(" @ 0x") {
            last_internal_error = Some(line);
        }
    }

    if let Some(internal) = last_internal_error {
        return truncate_for_display(&clean_ffmpeg_error_message(internal), 150);
    }

    if let Some(last) = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
        return truncate_for_display(&clean_ffmpeg_error_message(last), 150);
    }

    match exit_code {
        Some(code) => format!("Encoding failed (exit code {code})"),
        None => "Encoding failed (terminated by signal)".to_string(),
    }
}

/// Composes a concise diagnostic for DCP/IMF/BMX wrap-step failures by appending the
/// last meaningful stderr line after `base`.
pub fn extract_wrapper_error_reason(base: &str, stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        return base.to_string();
    }
    let last_line = trimmed
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(trimmed);
    truncate_for_display(&format!("{base}: {last_line}"), 150)
}

/// Extracts a concise reason from `avmenc` stderr.
pub fn extract_avmenc_error_reason(stderr: &str, exit_code: Option<i32>) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if let Some(explicit) = lines.iter().rev().find(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("fatal") || lower.contains("error") || lower.contains("unsupported")
    }) {
        return truncate_for_display(&format!("AV2 encoder: {explicit}"), 150);
    }
    if let Some(last) = lines.last() {
        return truncate_for_display(&format!("AV2 encoder failed: {last}"), 150);
    }
    match exit_code {
        Some(code) => format!("AV2 encoder failed (exit {code})"),
        None => "AV2 encoder failed".to_string(),
    }
}

/// Extracts a concise reason from `avmdec` stderr.
pub fn extract_avmdec_error_reason(stderr: &str, exit_code: Option<i32>) -> String {
    if let Some(last) = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
        return truncate_for_display(&format!("AV2 decoder failed: {last}"), 150);
    }
    match exit_code {
        Some(code) => format!("AV2 decoder failed (exit {code})"),
        None => "AV2 decoder failed".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_cleans_ffmpeg_component_error() {
        let stderr = "\
Input #0, mov,mp4, from 'clip.mp4':
  Duration: 00:00:10.00
[libx264 @ 0x55a1bc001234] width not divisible by 2 (1919x1080)
[vost#0:0/libx264 @ 0x55a1bc009999] Error while opening encoder - maybe incorrect parameters
";
        let reason = extract_ffmpeg_error_reason(stderr, Some(1));
        assert_eq!(
            reason,
            "[vost#0:0/libx264] Error while opening encoder - maybe incorrect parameters"
        );
    }

    #[test]
    fn falls_back_to_internal_component_error_and_truncates() {
        let stderr = "[libx264 @ 0x7fff1234] width not divisible by 2 (1919x1080)\n";
        assert_eq!(
            extract_ffmpeg_error_reason(stderr, Some(1)),
            "[libx264] width not divisible by 2 (1919x1080)"
        );

        let empty = extract_ffmpeg_error_reason("", Some(234));
        assert_eq!(empty, "Encoding failed (exit code 234)");
    }

    #[test]
    fn extracts_avmenc_and_wrapper_errors() {
        let avm = "Pass 1/1 frame 0/10\nFatal: Unsupported bit depth 12\n";
        assert_eq!(
            extract_avmenc_error_reason(avm, Some(1)),
            "AV2 encoder: Fatal: Unsupported bit depth 12"
        );
        let wrap = extract_wrapper_error_reason("bmxtranswrap failed", "INFO: opening\nERROR: invalid essence\n");
        assert_eq!(wrap, "bmxtranswrap failed: ERROR: invalid essence");
    }
}
