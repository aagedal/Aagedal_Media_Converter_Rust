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
    #[serde(default = "crate::default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub replace_spaces_with_underscores: bool,
    #[serde(default)]
    pub convert_scandinavian_chars: bool,
    #[serde(default)]
    pub remove_special_chars: bool,
    #[serde(default)]
    pub special_char_mode: SpecialCharRemovalMode,
    #[serde(default = "crate::default_true")]
    pub include_preset_suffix: bool,
    #[serde(default = "default_counter_padding")]
    pub counter_padding: u8,
    #[serde(default = "default_next_counter")]
    pub next_counter: u64,
    /// Optional `{date}` token format override (`None` defaults to `YYYY-MM-DD`).
    #[serde(default)]
    pub date_format: Option<crate::settings::CommentDateFormat>,
    /// Free-form `{date}` pattern in Unicode/Swift `DateFormatter` syntax (e.g. `yyyyMMdd_HHmm`).
    /// When set and non-blank it replaces `date_format`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_pattern: Option<String>,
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
            date_pattern: None,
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
/// - `{date}`: current local date (`YYYY-MM-DD`, or the custom date format or pattern)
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
    let custom_date_pattern = processing
        .date_pattern
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    // Local time, like Swift's `DateFormatter` in `FileNameProcessor`.
    let now = DateTimeParts::now_local();
    let date = if let Some(pattern) = custom_date_pattern {
        format_date_pattern(pattern, &now)
    } else {
        let raw_date = format!("{:04}-{:02}-{:02}", now.year, now.month, now.day);
        processing
            .date_format
            .map(|fmt| fmt.format_ymd(&raw_date))
            .unwrap_or(raw_date)
    };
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

/// Calendar and clock fields for [`format_date_pattern`] and the `{date}` token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTimeParts {
    pub year: i64,
    /// 1–12.
    pub month: u32,
    /// 1–31.
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Monday … 6 = Sunday.
    pub weekday: u32,
}

impl DateTimeParts {
    /// Splits seconds since the Unix epoch into UTC calendar and clock fields.
    pub fn from_unix_secs(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = yoe + era * 400 + i64::from(month <= 2);
        Self {
            year,
            month,
            day,
            hour: (rem / 3600) as u32,
            minute: (rem % 3600 / 60) as u32,
            second: (rem % 60) as u32,
            // 1970-01-01 was a Thursday.
            weekday: (days + 3).rem_euclid(7) as u32,
        }
    }

    /// Local calendar and clock fields at the instant `secs`, with the local offset east of
    /// UTC that `utc_offset_at` gives for it (e.g. [`crate::local_utc_offset_at`]).
    pub fn from_unix_secs_local(secs: i64, utc_offset_at: &dyn Fn(i64) -> i64) -> Self {
        Self::from_unix_secs(secs.saturating_add(utc_offset_at(secs)))
    }

    pub fn now_utc() -> Self {
        Self::from_unix_secs(now_unix_secs())
    }

    /// The current local date and time (Swift's `DateFormatter` uses the local time zone).
    pub fn now_local() -> Self {
        Self::from_unix_secs_local(now_unix_secs(), &crate::local_time::local_utc_offset_at)
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const WEEKDAY_NAMES: [&str; 7] = [
    "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday",
];

/// Formats a Unicode date pattern, the syntax Swift's `DateFormatter.dateFormat` uses.
///
/// Supported fields: `y` (year; `yy` = two digits), `M`/`L` (month; `MMM` = "Jan",
/// `MMMM` = "January"), `d` (day), `E` (weekday; `EEEE` = "Monday"), `H` (hour 0–23),
/// `h` (hour 1–12), `m` (minute), `s` (second) and `a` (AM/PM). Text in single quotes is
/// copied as is and `''` is an apostrophe. Other characters, including unsupported
/// letters, are copied unchanged. English names only (Swift uses the `en_US_POSIX` locale).
pub fn format_date_pattern(pattern: &str, parts: &DateTimeParts) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            if chars.get(i + 1) == Some(&'\'') {
                out.push('\'');
                i += 2;
                continue;
            }
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        out.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        let mut n = 1;
        while chars.get(i + n) == Some(&c) {
            n += 1;
        }
        let pad = |value: i64| format!("{value:0n$}");
        let month_name = MONTH_NAMES[(parts.month.clamp(1, 12) - 1) as usize];
        let weekday_name = WEEKDAY_NAMES[(parts.weekday % 7) as usize];
        let field = match c {
            'y' if n == 2 => format!("{:02}", parts.year.rem_euclid(100)),
            'y' => pad(parts.year),
            'M' | 'L' => match n {
                1 | 2 => pad(i64::from(parts.month)),
                3 => month_name[..3].to_string(),
                4 => month_name.to_string(),
                _ => month_name[..1].to_string(),
            },
            'd' => pad(i64::from(parts.day)),
            'E' => match n {
                1..=3 => weekday_name[..3].to_string(),
                4 => weekday_name.to_string(),
                _ => weekday_name[..1].to_string(),
            },
            'H' => pad(i64::from(parts.hour)),
            'h' => pad(i64::from((parts.hour + 11) % 12 + 1)),
            'm' => pad(i64::from(parts.minute)),
            's' => pad(i64::from(parts.second)),
            'a' => if parts.hour < 12 { "AM" } else { "PM" }.to_string(),
            _ => chars[i..i + n].iter().collect(),
        };
        out.push_str(&field);
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_parts_from_unix_secs_match_known_dates() {
        let epoch = DateTimeParts::from_unix_secs(0);
        assert_eq!((epoch.year, epoch.month, epoch.day, epoch.weekday), (1970, 1, 1, 3));
        // 2024-02-29 13:05:09 UTC, a Thursday.
        let leap = DateTimeParts::from_unix_secs(1_709_211_909);
        assert_eq!(
            (leap.year, leap.month, leap.day, leap.hour, leap.minute, leap.second, leap.weekday),
            (2024, 2, 29, 13, 5, 9, 3)
        );
    }

    #[test]
    fn date_parts_use_local_time() {
        // 2027-01-04 23:30 UTC is 2027-01-05 00:30 in Oslo (CET, +1 h).
        let oslo = crate::local_time::tests::oslo_2027;
        let p = DateTimeParts::from_unix_secs_local(1_799_105_400, &oslo);
        assert_eq!(format_date_pattern("yyyyMMdd_HHmm", &p), "20270105_0030");
        // Summer time: 2027-07-01 22:30 UTC is 2027-07-02 00:30 CEST.
        let p = DateTimeParts::from_unix_secs_local(1_814_481_000, &oslo);
        assert_eq!(format_date_pattern("yyyy-MM-dd HH:mm", &p), "2027-07-02 00:30");
    }

    #[test]
    fn formats_swift_style_date_patterns() {
        let p = DateTimeParts {
            year: 2027,
            month: 1,
            day: 5,
            hour: 14,
            minute: 7,
            second: 3,
            weekday: 1,
        };
        assert_eq!(format_date_pattern("yyyyMMdd", &p), "20270105");
        assert_eq!(format_date_pattern("yy-M-d", &p), "27-1-5");
        assert_eq!(format_date_pattern("dd MMM yyyy", &p), "05 Jan 2027");
        assert_eq!(format_date_pattern("EEEE, MMMM d", &p), "Tuesday, January 5");
        assert_eq!(format_date_pattern("EEE_HHmmss", &p), "Tue_140703");
        assert_eq!(format_date_pattern("h.mm a", &p), "2.07 PM");
        assert_eq!(format_date_pattern("yyyy'w'dd 'o''clock' ''", &p), "2027w05 o'clock '");
        assert_eq!(format_date_pattern("yyyy-Q", &p), "2027-Q");
    }

    #[test]
    fn custom_date_pattern_overrides_the_date_format_in_templates() {
        let today = DateTimeParts::now_local();
        let proc = FileNameProcessingSettings {
            date_format: Some(crate::settings::CommentDateFormat::DdMmYyyyDot),
            date_pattern: Some("yyyyMMdd".into()),
            ..Default::default()
        };
        let s = render_filename_stem_full(
            "{name}_{date}",
            "clip",
            "",
            "",
            None,
            None,
            None,
            None,
            &proc,
        );
        assert_eq!(s, format!("clip_{}", format_date_pattern("yyyyMMdd", &today)));

        let blank = FileNameProcessingSettings {
            date_pattern: Some("  ".into()),
            ..proc
        };
        let s = render_filename_stem_full(
            "{date}", "clip", "", "", None, None, None, None, &blank,
        );
        assert_eq!(s, format_date_pattern("dd.MM.yyyy", &today));
    }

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
