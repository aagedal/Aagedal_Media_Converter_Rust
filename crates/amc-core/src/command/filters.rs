use super::FfmpegCommandBuilder;
use crate::metadata::MediaMetadata;
use crate::preset::{ExportPreset, PresetOptions};
use crate::subtitles::SubtitleAttachmentPlan;
use std::path::Path;

impl FfmpegCommandBuilder {
    pub fn desqueeze_filter(max_short_edge: Option<u32>) -> String {
        let base = "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1";
        match max_short_edge {
            Some(max) => format!(
                "{base},scale=w='if(lte(iw,ih),min({max},iw),-2)':h='if(lte(iw,ih),-2,min({max},ih))'"
            ),
            None => base.to_string(),
        }
    }

    pub fn desqueeze_forced_16x9(width: u32, height: u32) -> String {
        format!(
            "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1,scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:-1:-1:color=black"
        )
    }

    /// Ensures primary video (and optionally audio) streams from input 0 remain mapped before
    /// appending an explicit `-map` flag (for Custom1..10 presets that omit `-map` and would
    /// otherwise lose automatic stream selection as soon as any explicit `-map` is added).
    pub(super) fn ensure_explicit_primary_maps(args: &mut Vec<String>, include_audio: bool) {
        if args.iter().any(|a| a == "-map") {
            return;
        }
        let has_vn = args.iter().any(|a| a == "-vn");
        let has_an = args.iter().any(|a| a == "-an");
        if !has_vn {
            args.extend(["-map".into(), "0:v:0?".into()]);
        }
        if include_audio && !has_an {
            args.extend(["-map".into(), "0:a?".into()]);
        }
    }

    /// Emits Matroska font attachment mapping/tag restoration without duplicating `-map 0:t:N`
    /// when whole-file `-map 0` is active (which already maps every attachment stream).
    pub(super) fn apply_subtitle_attachments(args: &mut Vec<String>, attach_plan: SubtitleAttachmentPlan) {
        let has_whole_map = args.windows(2).any(|w| w[0] == "-map" && w[1] == "0");
        if !has_whole_map {
            args.extend(attach_plan.arguments());
            return;
        }
        match attach_plan {
            SubtitleAttachmentPlan::CopyRestoringTags { count } => {
                for idx in 0..count {
                    args.push(format!("-map_metadata:s:t:{idx}"));
                    args.push(format!("0:s:t:{idx}"));
                }
            }
            SubtitleAttachmentPlan::CopyAll => {}
            SubtitleAttachmentPlan::Omit => {
                if SubtitleAttachmentPlan::strips_stream_metadata(args) {
                    args.extend(["-map".into(), "-0:t?".into()]);
                }
            }
        }
    }

    /// Finds the primary video filter flag index (`-vf`, `-filter:v`, `-filter:v:0`) so custom
    /// presets using `-filter:v` aliases integrate cleanly with crop/rotation/deinterlace/subtitles.
    pub(super) fn find_video_filter_arg_index(args: &[String]) -> Option<usize> {
        args.iter()
            .position(|a| matches!(a.as_str(), "-vf" | "-filter:v" | "-filter:v:0"))
    }

    /// Prepends a filter clause to the very beginning of `-vf` (e.g., manual `bwdif` deinterlacing).
    pub(super) fn prepend_video_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            args[vf_idx + 1] = format!("{vf_clause},{existing}");
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    /// Inserts picture geometry/deinterlace filters BEFORE forced 16:9 broadcast scale+pad,
    /// CineForm mod-16 pad, GIF palette split, broadcast re-interlacing, or hardware upload so
    /// rotated clips still conform to target frame dimensions.
    pub(super) fn insert_video_transform_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let anchor = existing
                .find(",pad=w=ceil(iw/16)*16")
                .or_else(|| {
                    existing
                        .find(":force_original_aspect_ratio=decrease")
                        .and_then(|pos| existing[..pos].rfind(",scale="))
                })
                .or_else(|| existing.find(",split[s0][s1]"))
                .or_else(|| {
                    existing
                        .find(",fps=50,tinterlace=")
                        .or_else(|| existing.find(",fps=60000/1001,tinterlace="))
                        .or_else(|| existing.find(",tinterlace="))
                });
            if let Some(pos) = anchor {
                let (before, after) = existing.split_at(pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else {
                args[vf_idx + 1] = format!("{existing},{vf_clause}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    pub(super) fn prepend_color_matrix_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            // Keep untagged SDR BT.601->BT.709 matrix conversion BEFORE RGB/LUT3D/EQ/subtitle
            // filters (and before hwupload/tinterlace), placing it immediately after any leading
            // deinterlacer (`yadif`/`bwdif`) so fields are progressive first.
            let mut insert_at = 0usize;
            for prefix in ["bwdif=", "bwdif,", "yadif=", "yadif,"] {
                if existing.starts_with(prefix) {
                    if let Some(comma) = existing.find(',') {
                        insert_at = comma + 1;
                    }
                    break;
                }
            }
            if insert_at > 0 && insert_at <= existing.len() {
                let (before, after) = existing.split_at(insert_at);
                args[vf_idx + 1] = format!("{before}{vf_clause},{after}");
            } else {
                args[vf_idx + 1] = format!("{vf_clause},{existing}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    pub(super) fn append_video_filter(args: &mut Vec<String>, vf_clause: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let is_hwupload = vf_clause.contains("hwupload");
            // For GIF palettegen/paletteuse chains, insert new filters BEFORE `split[s0][s1]`
            // so filters (like subtitle burn-in) operate on true-color frames rather than `pal8`.
            if !is_hwupload && let Some(split_pos) = existing.find(",split[s0][s1]") {
                let (before, after) = existing.split_at(split_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else if !is_hwupload
                && let Some(hw_pos) = existing
                    .find(",format=p010|nv12,hwupload")
                    .or_else(|| existing.find(",format=nv12,hwupload"))
                    .or_else(|| existing.find(",hwupload"))
            {
                // Keep all software filters (such as untagged SDR color-matrix scale) BEFORE
                // VA-API hardware surface upload (`hwupload`).
                let (before, after) = existing.split_at(hw_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else if !is_hwupload
                && let Some(interlace_pos) = existing
                    .find(",fps=50,tinterlace=")
                    .or_else(|| existing.find(",fps=60000/1001,tinterlace="))
                    .or_else(|| existing.find(",tinterlace="))
            {
                // Keep progressive filters (deinterlace, rotation, fades, subtitle burn-in)
                // BEFORE broadcast TV re-interlacing (`tinterlace` + `fieldorder=tff`).
                let (before, after) = existing.split_at(interlace_pos);
                args[vf_idx + 1] = format!("{before},{vf_clause}{after}");
            } else {
                args[vf_idx + 1] = format!("{existing},{vf_clause}");
            }
        } else {
            args.push("-vf".into());
            args.push(vf_clause.to_string());
        }
    }

    pub(super) fn inject_crop_filter(args: &mut Vec<String>, crop_filter: &str) {
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            // Place crop right after the initial SAR desqueeze step so aspect ratios match oriented square pixels
            let base_desqueeze = "scale='trunc(ih*dar/2)*2:trunc(ih/2)*2',setsar=1/1";
            if let Some(rest) = existing.strip_prefix(base_desqueeze) {
                args[vf_idx + 1] = format!("{base_desqueeze},{crop_filter}{rest}");
            } else {
                args[vf_idx + 1] = format!("{crop_filter},{existing}");
            }
        } else {
            args.push("-vf".into());
            args.push(crop_filter.to_string());
        }
    }

    /// Merges a flag like `+use_metadata_tags` into an existing `-movflags` argument, or appends
    /// `-movflags <flag>` if none exists yet.
    pub(super) fn ensure_movflag(args: &mut Vec<String>, flag: &str) {
        let bare = flag.trim_start_matches('+');
        if let Some(pos) = args.iter().position(|a| a == "-movflags")
            && pos + 1 < args.len()
        {
            if !args[pos + 1].contains(bare) {
                args[pos + 1].push_str(flag);
            }
        } else {
            args.extend(["-movflags".into(), flag.into()]);
        }
    }

    /// Auto-injects `bwdif=mode=send_field:parity=auto:deint=all` at the start of `-vf` for
    /// interlaced sources unless a deinterlace filter (`bwdif`/`yadif`) is already present.
    pub(super) fn apply_auto_deinterlace(args: &mut Vec<String>) {
        const BWDIF: &str = "bwdif=mode=send_field:parity=auto:deint=all";
        if let Some(vf_idx) = Self::find_video_filter_arg_index(args)
            && vf_idx + 1 < args.len()
        {
            let existing = &args[vf_idx + 1];
            let has_deint = existing.split(',').any(|stage| {
                let name = stage
                    .trim()
                    .split(['=', '@'])
                    .next()
                    .unwrap_or("");
                name == "bwdif" || name == "yadif"
            });
            if !has_deint {
                args[vf_idx + 1] = format!("{BWDIF},{existing}");
            }
        } else {
            args.extend(["-vf".into(), BWDIF.into()]);
        }
    }

    /// Protects untagged SDR YUV sources from BT.601<->BT.709 color shifts when a preset scales
    /// across the SD/HD boundary (Swift `UntaggedColorPlan`).
    pub(super) fn apply_untagged_sdr_color_plan(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        meta: &MediaMetadata,
        input: &Path,
    ) {
        if matches!(
            preset,
            ExportPreset::Dcp
                | ExportPreset::Imf
                | ExportPreset::StreamCopy
                | ExportPreset::ImageSequence
                | ExportPreset::AnimatedStill
                | ExportPreset::AudioOnly
                | ExportPreset::Av2
                | ExportPreset::WaveformVideo
        ) {
            return;
        }
        let Some(video) = meta.primary_video() else {
            return;
        };
        let cs_untagged = video
            .color_space
            .as_deref()
            .map(str::trim)
            .is_none_or(|s| s.is_empty() || s.eq_ignore_ascii_case("unknown") || s.eq_ignore_ascii_case("unspecified"));
        if !cs_untagged {
            return;
        }
        // Skip HDR / wide-gamut sources
        let is_hdr_trc = video.color_transfer.as_deref().is_some_and(|t| {
            !matches!(
                t.to_ascii_lowercase().as_str(),
                "bt709" | "smpte170m" | "bt470bg" | "bt470m" | "gamma22" | "gamma28" | "bt601"
                    | "iec61966-2-1" | "unknown" | "unspecified"
            )
        });
        let is_wide_primaries = video.color_primaries.as_deref().is_some_and(|p| {
            matches!(
                p.to_ascii_lowercase().as_str(),
                "bt2020" | "smpte431" | "smpte432"
            )
        });
        if is_hdr_trc || is_wide_primaries {
            return;
        }
        // Only apply to YUV sources
        let is_rgb = video.pixel_format.as_deref().is_some_and(|pf| {
            let l = pf.to_ascii_lowercase();
            l.starts_with("rgb") || l.starts_with("bgr") || l.starts_with("gbr") || l.starts_with("argb") || l.starts_with("abgr") || l.starts_with("gray")
        });
        if is_rgb {
            return;
        }
        if args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-colorspace" | "-color_primaries" | "-color_trc" | "-color_range"
                    | "-colorspace:v" | "-color_primaries:v" | "-color_trc:v" | "-s"
            )
        }) {
            return;
        }

        let (Some(src_w), Some(src_h)) = (video.width, video.height) else {
            return;
        };
        let src_is_hd = src_w >= 1280 || src_h > 576;

        // Predict whether output dimensions cross the SD/HD threshold
        let target_dims: Option<(u32, u32)> = match preset {
            ExportPreset::TvHevc | ExportPreset::TvAvcIntra => options.tv_resolution.dimensions(),
            ExportPreset::XdcamHd422 => Some(options.xdcam_format.dimensions()),
            ExportPreset::H264 | ExportPreset::H265 | ExportPreset::Av1 | ExportPreset::Vp9 => {
                options.resolution_limit.max_short_edge().map(|short_e| {
                    let scale = (short_e as f64 / src_w.min(src_h).max(1) as f64).min(1.0);
                    (
                        ((src_w as f64 * scale).round() as u32).max(2),
                        ((src_h as f64 * scale).round() as u32).max(2),
                    )
                })
            }
            ExportPreset::Proxy => options.proxy_resolution.max_short_edge().map(|short_e| {
                let scale = (short_e as f64 / src_w.min(src_h).max(1) as f64).min(1.0);
                (
                    ((src_w as f64 * scale).round() as u32).max(2),
                    ((src_h as f64 * scale).round() as u32).max(2),
                )
            }),
            _ => None,
        };
        let Some((out_w, out_h)) = target_dims else {
            return;
        };
        let out_is_hd = out_w >= 1280 || out_h > 576;
        if src_is_hd == out_is_hd {
            return;
        }

        let input_str = input.to_string_lossy();
        let Some(input_idx) = args
            .windows(2)
            .position(|w| w[0] == "-i" && w[1] == input_str.as_ref())
        else {
            return;
        };

        let in_opts: Vec<String> = if src_is_hd {
            vec![
                "-colorspace".into(),
                "bt709".into(),
                "-color_primaries".into(),
                "bt709".into(),
                "-color_trc".into(),
                "bt709".into(),
            ]
        } else {
            let std_name = if src_h == 576 { "bt470bg" } else { "smpte170m" };
            Self::prepend_color_matrix_filter(
                args,
                &format!("scale=in_color_matrix={std_name}:out_color_matrix=bt709"),
            );
            vec![
                "-colorspace".into(),
                std_name.into(),
                "-color_primaries".into(),
                std_name.into(),
                "-color_trc".into(),
                "bt709".into(),
            ]
        };
        args.extend([
            "-colorspace".into(),
            "bt709".into(),
            "-color_primaries".into(),
            "bt709".into(),
            "-color_trc".into(),
            "bt709".into(),
        ]);
        args.splice(input_idx..input_idx, in_opts);
    }
}

pub(super) fn parse_hex_to_ffmpeg(raw: &str) -> Option<String> {
    let hex = raw.trim().trim_start_matches('#').trim_start_matches("0x");
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(format!("0x{}", hex.to_ascii_lowercase()))
    } else {
        None
    }
}
