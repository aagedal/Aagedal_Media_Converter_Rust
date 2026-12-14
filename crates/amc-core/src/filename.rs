use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_FILENAME_TEMPLATE: &str = "{name}{suffix}";

/// 3-tier special character sanitization mode (ported from Swift `FileNameSettingsView.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SpecialCharRemovalMode {
    #[default]
    Off,
    /// Strip OS-illegal / shell-hostile symbols while keeping Unicode letters & accents.
    Loose,
    /// Restrict to plain ASCII alphanumerics plus `_`, `-`, `.`, and space.
    Strict,
}

impl SpecialCharRemovalMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Loose, Self::Strict];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Loose => "Loose (Keep Unicode)",
            Self::Strict => "Strict (ASCII Only)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Loose,
            Self::Loose => Self::Strict,
            Self::Strict => Self::Off,
        }
    }
}

/// Filename sanitization, preset suffix, and `{counter}` configuration
/// (ported from Swift `FileNameSettings.swift` + `FileNameProcessor.swift`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNameProcessingSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub replace_spaces_with_underscores: bool,
    #[serde(default)]
    pub convert_scandinavian_chars: bool,
    #[serde(default)]
    pub remove_special_chars: bool,
    #[serde(default)]
    pub special_char_mode: SpecialCharRemovalMode,
    #[serde(default = "default_true")]
    pub include_preset_suffix: bool,
    #[serde(default = "default_counter_padding")]
    pub counter_padding: u8,
    #[serde(default = "default_next_counter")]
    pub next_counter: u64,
    /// Optional `{date}` token format override (`None` defaults to `YYYY-MM-DD`).
    #[serde(default)]
    pub date_format: Option<crate::settings::CommentDateFormat>,
}

fn default_true() -> bool {
    true
}

fn default_counter_padding() -> u8 {
    3
}

fn default_next_counter() -> u64 {
    1
}

impl Default for FileNameProcessingSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            replace_spaces_with_underscores: false,
            convert_scandinavian_chars: false,
            remove_special_chars: false,
            special_char_mode: SpecialCharRemovalMode::Off,
            include_preset_suffix: true,
            counter_padding: default_counter_padding(),
            next_counter: default_next_counter(),
            date_format: None,
        }
    }
}

impl FileNameProcessingSettings {
    /// Effective special-character removal mode (upgrades legacy `remove_special_chars = true` to `Loose`).
    pub fn effective_special_char_mode(&self) -> SpecialCharRemovalMode {
        if self.special_char_mode != SpecialCharRemovalMode::Off {
            self.special_char_mode
        } else if self.remove_special_chars {
            SpecialCharRemovalMode::Loose
        } else {
            SpecialCharRemovalMode::Off
        }
    }

    /// Applies configured filename sanitization rules to a source filename stem.
    pub fn sanitize_source_stem(&self, stem: &str) -> String {
        if !self.enabled {
            return stem.to_string();
        }
        let mode = self.effective_special_char_mode();
        let mut out = String::with_capacity(stem.len() + 8);
        for ch in stem.chars() {
            if self.convert_scandinavian_chars {
                match ch {
                    'æ' => {
                        out.push_str("ae");
                        continue;
                    }
                    'Æ' => {
                        out.push_str("AE");
                        continue;
                    }
                    'ø' => {
                        out.push('o');
                        continue;
                    }
                    'Ø' => {
                        out.push('O');
                        continue;
                    }
                    'å' => {
                        out.push_str("aa");
                        continue;
                    }
                    'Å' => {
                        out.push_str("AA");
                        continue;
                    }
                    _ => {}
                }
            }
            if self.replace_spaces_with_underscores && ch.is_whitespace() {
                out.push('_');
                continue;
            }
            match mode {
                SpecialCharRemovalMode::Off => {}
                SpecialCharRemovalMode::Loose => {
                    // Swift Loose mode keeps Unicode letters and safe punctuation,
                    // stripping only OS-forbidden characters (`/\:*?"<>|`) and controls.
                    if ch.is_control()
                        || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    {
                        continue;
                    }
                }
                SpecialCharRemovalMode::Strict => {
                    if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ' ')) {
                        continue;
                    }
                }
            }
            out.push(ch);
        }
        let trimmed = out.trim().trim_matches(|c| c == '_' || c == '-');
        if trimmed.is_empty() {
            "unnamed".to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn format_counter(&self, value: u64) -> String {
        let width = usize::from(self.counter_padding.clamp(1, 6));
        format!("{value:0width$}")
    }

    /// Reserves and advances the sequential counter (saturating at `u64::MAX`).
    pub fn reserve_counter(&mut self) -> u64 {
        let current = self.next_counter.max(1);
        self.next_counter = current.saturating_add(1);
        current
    }
}

/// Renders a safe output filename stem from a template supporting:
/// - `{name}` / `{sourceName}`: source filename without extension
/// - `{suffix}` / `{presetSuffix}`: preset file suffix (e.g. `_h264`, `_prores`)
/// - `{preset}`: filename-safe preset identifier
/// - `{resolution}`: target resolution label if known (e.g. `1080p`), else empty
/// - `{framerate}`: target or source frame rate label if known (e.g. `25p`), else empty
/// - `{counter}`: zero-padded sequence counter
/// - `{date}`: current UTC date (`YYYY-MM-DD`)
/// - `{comment}`: optional per-clip comment (sanitized)
pub fn render_filename_stem(
    template: &str,
    source_stem: &str,
    suffix: &str,
    preset_tag: &str,
    resolution: Option<&str>,
) -> String {
    render_filename_stem_with_comment(template, source_stem, suffix, preset_tag, resolution, None)
}

pub fn render_filename_stem_with_comment(
    template: &str,
    source_stem: &str,
    suffix: &str,
    preset_tag: &str,
    resolution: Option<&str>,
    comment: Option<&str>,
) -> String {
    render_filename_stem_full(
        template,
        source_stem,
        suffix,
        preset_tag,
        resolution,
        None,
        comment,
        None,
        &FileNameProcessingSettings::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_filename_stem_full(
    template: &str,
    source_stem: &str,
    suffix: &str,
    preset_tag: &str,
    resolution: Option<&str>,
    framerate: Option<&str>,
    comment: Option<&str>,
    counter: Option<u64>,
    processing: &FileNameProcessingSettings,
) -> String {
    let tpl = if template.trim().is_empty() {
        DEFAULT_FILENAME_TEMPLATE
    } else {
        template.trim()
    };

    let clean_stem = processing.sanitize_source_stem(source_stem);
    let effective_suffix = if processing.include_preset_suffix {
        suffix
    } else {
        ""
    };
    let raw_date = current_utc_date();
    let date = processing
        .date_format
        .map(|fmt| fmt.format_ymd(&raw_date))
        .unwrap_or(raw_date);
    let res = resolution.unwrap_or("");
    let fps = framerate.unwrap_or("");
    let comment_clean = comment.map(str::trim).unwrap_or("");
    let counter_str = processing.format_counter(counter.unwrap_or(processing.next_counter.max(1)));

    let expanded = expand_template_single_pass(
        tpl,
        &[
            ("{name}", clean_stem.as_str()),
            ("{sourceName}", clean_stem.as_str()),
            ("{suffix}", effective_suffix),
            ("{presetSuffix}", effective_suffix),
            ("{preset}", preset_tag),
            ("{resolution}", res),
            ("{framerate}", fps),
            ("{counter}", counter_str.as_str()),
            ("{date}", date.as_str()),
            ("{comment}", comment_clean),
        ],
    );

    if let Some(clean) = sanitize_output_stem(&expanded) {
        clean
    } else {
        sanitize_output_stem(&format!("{clean_stem}{effective_suffix}"))
            .unwrap_or_else(|| "output".to_string())
    }
}

/// Performs single-pass token substitution so substituted values (e.g. a filename containing
/// `{date}` or `{comment}`) are never re-expanded by subsequent tokens.
fn expand_template_single_pass(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while !rest.is_empty() {
        if rest.starts_with('{')
            && let Some((_, val)) = replacements.iter().find(|(tok, _)| rest.starts_with(tok))
        {
            let tok = replacements
                .iter()
                .find(|(t, _)| rest.starts_with(t))
                .map(|(t, _)| *t)
                .unwrap_or("");
            out.push_str(val);
            rest = &rest[tok.len()..];
            continue;
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        } else {
            break;
        }
    }
    out
}

/// Sanitizes a single output filename stem so it can never contain path separators,
/// NUL bytes, control characters, cross-platform reserved characters (`*?"<>|:`), or
/// traversal-only names like `"."` / `".."`.
pub fn sanitize_output_stem(raw: &str) -> Option<String> {
    let sanitized: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect();
    let trimmed = sanitized.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.chars().all(|c| c == '.') {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let is_windows_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_windows_reserved {
        Some(format!("_{trimmed}"))
    } else {
        Some(trimmed.to_string())
    }
}

/// Converts current UTC unix timestamp to `YYYY-MM-DD` (Howard Hinnant's civil-from-days algorithm).
fn current_utc_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_variables_and_sanitizes_slashes() {
        let s = render_filename_stem(
            "{name}_{preset}_{resolution}",
            "clip01",
            "_h264",
            "h264",
            Some("1080p"),
        );
        assert_eq!(s, "clip01_h264_1080p");

        let safe = render_filename_stem("{name}/evil", "a:b", "_copy", "copy", None);
        assert_eq!(safe, "a_b_evil");
    }

    #[test]
    fn processes_scandinavian_spaces_special_chars_and_counter() {
        let proc = FileNameProcessingSettings {
            enabled: true,
            replace_spaces_with_underscores: true,
            convert_scandinavian_chars: true,
            special_char_mode: SpecialCharRemovalMode::Strict,
            include_preset_suffix: false,
            counter_padding: 4,
            next_counter: 7,
            ..Default::default()
        };
        let s = render_filename_stem_full(
            "{sourceName}_{counter}_{framerate}{presetSuffix}",
            "Ålesund Båt & Fjord (Øst)!",
            "_prores",
            "prores",
            None,
            Some("50p"),
            None,
            Some(7),
            &proc,
        );
        assert_eq!(s, "AAlesund_Baat__Fjord_Ost_0007_50p");

        // Loose mode keeps safe punctuation while stripping OS-forbidden characters.
        let loose = FileNameProcessingSettings {
            enabled: true,
            special_char_mode: SpecialCharRemovalMode::Loose,
            ..Default::default()
        };
        assert_eq!(
            loose.sanitize_source_stem("Clip (Take 1) : Final?"),
            "Clip (Take 1)  Final"
        );
        assert_eq!(loose.sanitize_source_stem("___---"), "unnamed");
    }
}
