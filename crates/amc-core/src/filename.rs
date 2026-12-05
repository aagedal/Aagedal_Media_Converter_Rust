use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_FILENAME_TEMPLATE: &str = "{name}{suffix}";

/// Renders a safe output filename stem from a template supporting:
/// - `{name}`: source filename without extension
/// - `{suffix}`: preset file suffix (e.g. `_h264`, `_prores`)
/// - `{preset}`: filename-safe preset identifier
/// - `{resolution}`: target resolution label if known (e.g. `1080p`), else empty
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
    let tpl = if template.trim().is_empty() {
        DEFAULT_FILENAME_TEMPLATE
    } else {
        template.trim()
    };

    let date = current_utc_date();
    let res = resolution.unwrap_or("");
    let comment_clean = comment.map(str::trim).unwrap_or("");

    let expanded = tpl
        .replace("{name}", source_stem)
        .replace("{suffix}", suffix)
        .replace("{preset}", preset_tag)
        .replace("{resolution}", res)
        .replace("{date}", &date)
        .replace("{comment}", comment_clean);

    let sanitized: String = expanded
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' | ':' => '_',
            other => other,
        })
        .collect();

    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        format!("{source_stem}{suffix}")
    } else {
        trimmed.to_string()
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
}
