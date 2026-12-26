use crate::policy::ensure_mcp_write_target_allowed;
use amc_core::{
    AppSettings, DownloadRequestOptions, DownloadSection, RcloneConfig, SubtitleOcrConfig,
    TranscriptFormat, WhisperConfig, WhisperModel, YtDlpQuality, assign_speaker_segments_to_words,
    parse_diarization_auto,
};
use amc_media::{
    CancelFlag, MediaBinaries, SubtitleEmbedTrack, embed_subtitle_into_video,
    embed_subtitles_into_video, ffmpeg_supports_whisper, find_local_wav2vec2_model,
    inspect_ytdlp_url_routed_with_policy, list_bitmap_subtitle_tracks, list_rclone_remotes,
    run_bitmap_subtitle_ocr, run_download_routed_with_policy, run_rclone_upload_with_sidecars,
    run_transcription,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) fn handle_download_url(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or("Missing `url`")?;
    if binaries.yt_dlp.is_none() && binaries.yt_dlp_rs.is_none() {
        return Err("Neither yt-dlp nor yt-dlp-rs binary was found".into());
    }
    let out_dir = args
        .get("output_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| settings.download_dir.clone());
    let quality = match args.get("quality").and_then(Value::as_str) {
        None => settings.ytdlp_quality,
        Some("best") => YtDlpQuality::Best,
        Some("1080p") => YtDlpQuality::Best1080p,
        Some("720p") => YtDlpQuality::Best720p,
        Some("mp3") => YtDlpQuality::AudioMp3,
        Some("m4a") => YtDlpQuality::AudioM4a,
        Some("opus") => YtDlpQuality::AudioOpus,
        Some(other) => {
            return Err(format!(
                "Unknown quality `{other}` (expected best, 1080p, 720p, mp3, m4a, or opus)"
            ));
        }
    };
    let section_start = args
        .get("section_start")
        .and_then(Value::as_str)
        .unwrap_or("");
    let section_end = args
        .get("section_end")
        .and_then(Value::as_str)
        .unwrap_or("");
    let section = DownloadSection::from_text_fields(section_start, section_end)?;
    let dl_opts = DownloadRequestOptions {
        section,
        live_from_start: args
            .get("live_from_start")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        deno_path: binaries.deno.clone(),
        growing_file_recording: settings.ytdlp_growing_file_recording,
        ..Default::default()
    };
    let (saved, engine) = run_download_routed_with_policy(
        binaries.yt_dlp.as_deref(),
        binaries.yt_dlp_rs.as_deref(),
        settings.prefer_ytdlp_rs,
        url,
        &out_dir,
        quality,
        settings.ytdlp_cookie_source,
        binaries.ffmpeg.as_deref(),
        binaries.ffprobe.as_deref(),
        &dl_opts,
        settings.ytdlp_allow_private_network,
        cancel,
        |_| {},
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "status": "done",
        "engine": engine.label(),
        "path": saved.display().to_string(),
    }))
}

pub(crate) fn handle_inspect_url(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    if binaries.yt_dlp.is_none() && binaries.yt_dlp_rs.is_none() {
        return Err("Neither yt-dlp nor yt-dlp-rs binary was found".into());
    }
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `url`")?;
    let (res, engine) = inspect_ytdlp_url_routed_with_policy(
        binaries.yt_dlp.as_deref(),
        binaries.yt_dlp_rs.as_deref(),
        settings.prefer_ytdlp_rs,
        url,
        settings.ytdlp_cookie_source,
        settings.ytdlp_allow_private_network,
    )
    .map_err(|e| e.to_string())?;
    let mut v = serde_json::to_value(res).map_err(|e| e.to_string())?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("engine".into(), json!(engine.label()));
    }
    Ok(v)
}

pub(crate) fn handle_route_download_url(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let url = args
        .get("url")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `url`")?;
    let op_name = args
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("metadata");
    let audio_only = args
        .get("audio_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let op = match op_name {
        "metadata" => amc_core::YtDlpOperation::Metadata,
        "playlist" => amc_core::YtDlpOperation::PlaylistListing,
        "post" => amc_core::YtDlpOperation::PostListing,
        "upcoming" => amc_core::YtDlpOperation::UpcomingStreamInfo,
        "download" => amc_core::YtDlpOperation::Download(amc_core::YtDlpDownloadOptions {
            section: false,
            audio_only,
            live_from_start: false,
            has_ffmpeg: binaries.ffmpeg.is_some(),
            has_ffprobe: binaries.ffprobe.is_some(),
        }),
        other => return Err(format!("Unknown operation `{other}`")),
    };
    let rs_ver = binaries
        .yt_dlp_rs
        .as_deref()
        .and_then(|p| amc_media::probe_tool_version(p, "--version"));
    let mem = amc_media::ytdlp_rs_failure_memory();
    let decision = amc_core::decide_ytdlp_engine(
        url,
        op,
        settings.prefer_ytdlp_rs && binaries.yt_dlp_rs.is_some() && !mem.is_disabled(),
        rs_ver.as_deref(),
        mem.is_skipped(url),
    );
    let site = amc_core::site_for_url(url).map(|s| s.id);
    Ok(json!({
        "url": url,
        "site": site,
        "engine": decision.engine.label(),
        "reason": decision.reason,
        "yt_dlp_available": binaries.yt_dlp.is_some(),
        "yt_dlp_rs_available": binaries.yt_dlp_rs.is_some(),
        "yt_dlp_rs_version": rs_ver,
    }))
}

pub(crate) fn handle_transcribe_media(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let input_str = args
        .get("input_path")
        .and_then(Value::as_str)
        .ok_or("Missing `input_path`")?;
    let ffmpeg = binaries
        .ffmpeg
        .as_deref()
        .ok_or("ffmpeg binary not found")?;
    let whisper = binaries.whisper.as_deref();
    if whisper.is_none() && !ffmpeg_supports_whisper(ffmpeg) {
        return Err("Neither Whisper CLI nor FFmpeg af_whisper filter is available".into());
    }
    let out_dir = args
        .get("output_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| settings.output_dir.clone());
    let model = match args.get("model").and_then(Value::as_str) {
        None => settings.whisper_model,
        Some("tiny") => WhisperModel::Tiny,
        Some("base") => WhisperModel::Base,
        Some("small") => WhisperModel::Small,
        Some("medium") => WhisperModel::Medium,
        Some("large-v3") => WhisperModel::LargeV3,
        Some("large-v3-turbo") => WhisperModel::LargeV3Turbo,
        Some(other) => {
            return Err(format!(
                "Unknown whisper model `{other}` (expected tiny, base, small, medium, large-v3, or large-v3-turbo)"
            ));
        }
    };
    let format = match args.get("format").and_then(Value::as_str) {
        None => settings.whisper_format,
        Some("srt") => TranscriptFormat::Srt,
        Some("vtt") => TranscriptFormat::Vtt,
        Some("txt") => TranscriptFormat::Txt,
        Some(other) => {
            return Err(format!(
                "Unknown transcript format `{other}` (expected srt, vtt, or txt)"
            ));
        }
    };
    let cfg = WhisperConfig {
        model,
        model_path: args
            .get("model_path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .or_else(|| settings.whisper_model_path.clone()),
        language: args
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| settings.whisper_language.clone()),
        translate_to_english: args
            .get("translate_to_english")
            .and_then(Value::as_bool)
            .unwrap_or(settings.whisper_translate_to_english),
        format,
        vad_enabled: args
            .get("vad_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(settings.whisper_vad_enabled),
        vad_model_path: settings.silero_vad_model_override.clone(),
        vad_threshold: args
            .get("vad_threshold")
            .and_then(Value::as_f64)
            .map(|v| (v as f32).clamp(0.05, 0.95))
            .unwrap_or(settings.whisper_vad_threshold),
        vad_min_speech_ms: settings.whisper_vad_min_speech_ms,
        vad_min_silence_ms: settings.whisper_vad_min_silence_ms,
        audio_stream_index: args
            .get("audio_stream_index")
            .and_then(Value::as_u64)
            .map(|v| v as usize),
        wav2vec2_enabled: args
            .get("wav2vec2_align")
            .and_then(Value::as_bool)
            .unwrap_or(settings.wav2vec2_enabled),
        wav2vec2_model_dir: args
            .get("wav2vec2_model_dir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .or_else(|| settings.wav2vec2_model_dir.clone()),
        speaker_style: settings.whisper_speaker_style,
        max_line_length: settings.whisper_max_line_length,
        vocabulary: settings.whisper_vocabulary.clone(),
        faster_transcription: settings.whisper_faster_transcription,
        ..Default::default()
    };
    let res = run_transcription(
        ffmpeg,
        whisper,
        Path::new(input_str),
        &out_dir,
        &cfg,
        cancel,
        |_| {},
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "status": "done",
        "output_path": res.output_path.display().to_string(),
        "srt_path": res.srt_path.display().to_string(),
        "vad_used": res.vad_used,
        "wav2vec2_aligned_words": res.wav2vec2_aligned_words,
        "segment_count": res.segments.len(),
        "segments": res.segments,
    }))
}

pub(crate) fn handle_align_transcript(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let input_str = args
        .get("input_path")
        .and_then(Value::as_str)
        .ok_or("Missing `input_path`")?;
    let srt_str = args
        .get("srt_path")
        .and_then(Value::as_str)
        .ok_or("Missing `srt_path`")?;
    let ffmpeg = binaries
        .ffmpeg
        .as_deref()
        .ok_or("ffmpeg binary not found")?;
    let explicit_dir = args
        .get("model_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| settings.wav2vec2_model_dir.clone());
    let model_dir = find_local_wav2vec2_model(explicit_dir.as_deref())
        .ok_or("Valid HuggingFace wav2vec2 model directory not found")?;
    let raw_srt = std::fs::read_to_string(srt_str).map_err(|e| e.to_string())?;
    let mut segments = amc_core::parse_srt(&raw_srt);
    if segments.is_empty() {
        return Err(format!(
            "No valid SRT subtitle cues found in {srt_str}; refusing to align or overwrite."
        ));
    }
    let audio_stream_index = args
        .get("audio_stream_index")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let aligned_words = amc_media::align_segments_with_wav2vec2_track(
        ffmpeg,
        &model_dir,
        Path::new(input_str),
        audio_stream_index,
        &mut segments,
        cancel,
        |_, _| {},
    )
    .map_err(|e| e.to_string())?;
    if args
        .get("write_srt")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && aligned_words > 0
    {
        amc_core::atomic_write_string(Path::new(srt_str), &amc_core::format_srt(&segments))
            .map_err(|e| e.to_string())?;
    }
    Ok(json!({
        "status": "done",
        "aligned_words": aligned_words,
        "segment_count": segments.len(),
        "segments": segments,
    }))
}

pub(crate) fn handle_ocr_bitmap_subtitles(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let input = PathBuf::from(
        args.get("input")
            .and_then(Value::as_str)
            .ok_or("Missing required argument `input`")?,
    );
    let list_only = args
        .get("list_tracks_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if list_only {
        let ffprobe = binaries
            .ffprobe
            .as_deref()
            .ok_or("ffprobe binary not found")?;
        let tracks = list_bitmap_subtitle_tracks(ffprobe, &input).map_err(|e| e.to_string())?;
        return Ok(json!({ "tracks": tracks }));
    }
    let tesseract = binaries
        .tesseract
        .as_deref()
        .ok_or("tesseract binary not found on PATH")?;
    let language = args
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or(&settings.ocr_language)
        .trim()
        .to_string();
    if !amc_media::is_valid_tesseract_language(&language) {
        return Err(format!(
            "Invalid `language` `{language}`: expected `auto` or `+`-separated Tesseract language codes (ASCII letters, digits, underscores only)."
        ));
    }
    if input
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("idx"))
    {
        let sub_lower = input.with_extension("sub");
        let sub_upper = input.with_extension("SUB");
        let sub_candidate = if sub_lower.is_file() {
            Some(sub_lower)
        } else if sub_upper.is_file() {
            Some(sub_upper)
        } else {
            None
        };
        if let Some(sub_path) = sub_candidate {
            crate::policy::ensure_mcp_read_target_allowed(&sub_path, settings)?;
        }
    }
    let track_index = args
        .get("track_index")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let output_srt = args
        .get("output_srt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| input.with_extension("ocr.srt"));
    ensure_mcp_write_target_allowed(&output_srt, settings)?;
    let cfg = SubtitleOcrConfig {
        language,
        trim_start: args.get("trim_start").and_then(Value::as_f64),
        trim_end: args.get("trim_end").and_then(Value::as_f64),
    };
    let res = run_bitmap_subtitle_ocr(
        binaries.ffmpeg.as_deref(),
        binaries.ffprobe.as_deref(),
        tesseract,
        &input,
        track_index,
        &cfg,
        &output_srt,
        cancel,
        |_| {},
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "srt_path": res.srt_path,
        "format": res.format.label(),
        "total_bitmap_frames": res.total_bitmap_frames,
        "cue_count": res.segments.len(),
    }))
}

pub(crate) fn handle_format_subtitle_cues(args: &Value) -> Result<Value, String> {
    let raw_srt = if let Some(txt) = args.get("srt_text").and_then(Value::as_str) {
        txt.to_string()
    } else if let Some(path) = args.get("srt_path").and_then(Value::as_str) {
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read SRT: {e}"))?
    } else {
        return Err("Provide either `srt_text` or `srt_path`".to_string());
    };
    let segs = amc_core::parse_srt(&raw_srt);
    let lang = args.get("language").and_then(Value::as_str);
    let sample: String = segs
        .iter()
        .take(20)
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let script = amc_core::TranscriptScript::detect(lang, &sample);
    let speaker_style = match args
        .get("speaker_style")
        .and_then(Value::as_str)
        .unwrap_or("off")
    {
        "off" => amc_core::SubtitleSpeakerStyle::Off,
        "dashes" => amc_core::SubtitleSpeakerStyle::Dashes,
        "names" => amc_core::SubtitleSpeakerStyle::Names,
        other => return Err(format!("Unknown speaker_style `{other}`")),
    };
    let max_line_length = args
        .get("max_line_length")
        .and_then(Value::as_u64)
        .map(|v| v as usize)
        .unwrap_or(42);
    let fmt = args.get("format").and_then(Value::as_str).unwrap_or("srt");
    let builder = amc_core::SubtitleCueBuilder {
        max_line_length,
        script,
        speaker_style,
        ..Default::default()
    };
    let mut words = amc_core::words_from_segments(&segs);
    let diarization_raw = if let Some(txt) = args.get("diarization_text").and_then(Value::as_str) {
        Some(txt.to_string())
    } else if let Some(path) = args.get("diarization_path").and_then(Value::as_str) {
        Some(
            std::fs::read_to_string(path)
                .map_err(|e| format!("Failed to read diarization file: {e}"))?,
        )
    } else {
        None
    };
    let mut speaker_turns = 0usize;
    if let Some(raw) = diarization_raw {
        let speaker_segs = parse_diarization_auto(&raw)?;
        speaker_turns = speaker_segs.len();
        assign_speaker_segments_to_words(&mut words, &speaker_segs, 0.5);
    }
    let cues = builder.build_cues(&words);
    let formatted = match fmt {
        "srt" => amc_core::SubtitleCueBuilder::format_cues_srt(&cues),
        "vtt" => amc_core::SubtitleCueBuilder::format_cues_vtt(&cues),
        other => {
            return Err(format!(
                "Unknown subtitle format `{other}` (expected `srt` or `vtt`)"
            ));
        }
    };
    Ok(json!({
        "script": format!("{script:?}"),
        "cue_count": cues.len(),
        "speaker_turns_applied": speaker_turns,
        "format": fmt,
        "output": formatted,
    }))
}

pub(crate) fn handle_embed_subtitles(
    args: &Value,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let ffmpeg = binaries
        .ffmpeg
        .as_deref()
        .ok_or("ffmpeg binary not found")?;
    let video_path = args
        .get("video_path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `video_path`")?;
    if let Some(tracks_arr) = args.get("tracks").and_then(Value::as_array) {
        if tracks_arr.is_empty() {
            return Err("`tracks` array must contain at least one subtitle track".into());
        }
        let mut tracks = Vec::with_capacity(tracks_arr.len());
        for item in tracks_arr {
            let srt = item
                .get("srt_path")
                .and_then(Value::as_str)
                .ok_or("Each item in `tracks` requires `srt_path`")?;
            tracks.push(SubtitleEmbedTrack {
                srt_path: PathBuf::from(srt),
                language: item
                    .get("language")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                is_default: item
                    .get("is_default")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                is_forced: item
                    .get("is_forced")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        let codec = embed_subtitles_into_video(ffmpeg, Path::new(video_path), &tracks, cancel)
            .map_err(|e| e.to_string())?;
        return Ok(json!({
            "status": "done",
            "video_path": video_path,
            "track_count": tracks.len(),
            "subtitle_codec": codec,
        }));
    }
    let srt_path = args
        .get("srt_path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `srt_path` (or `tracks`)")?;
    let language = args.get("language").and_then(Value::as_str);
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_default = args
        .get("is_default")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_forced = args
        .get("is_forced")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let codec = if title.is_some() || is_default || is_forced {
        embed_subtitles_into_video(
            ffmpeg,
            Path::new(video_path),
            &[SubtitleEmbedTrack {
                srt_path: PathBuf::from(srt_path),
                language: language.map(str::to_string),
                title,
                is_default,
                is_forced,
            }],
            cancel,
        )
    } else {
        embed_subtitle_into_video(
            ffmpeg,
            Path::new(video_path),
            Path::new(srt_path),
            language,
            cancel,
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "status": "done",
        "video_path": video_path,
        "srt_path": srt_path,
        "subtitle_codec": codec,
    }))
}

pub(crate) fn handle_list_rclone_remotes(binaries: &MediaBinaries) -> Result<Value, String> {
    let rclone = binaries
        .rclone
        .as_deref()
        .ok_or("rclone binary not found")?;
    let remotes = list_rclone_remotes(rclone).map_err(|e| e.to_string())?;
    Ok(json!({ "remotes": remotes }))
}

pub(crate) fn handle_upload_rclone(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let local_str = args
        .get("local_path")
        .and_then(Value::as_str)
        .ok_or("Missing `local_path`")?;
    let rclone = binaries
        .rclone
        .as_deref()
        .ok_or("rclone binary not found")?;
    let mut cfg = if let Some(profile_name) = args
        .get("profile_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let profile = settings
            .rclone
            .profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(profile_name))
            .ok_or_else(|| format!("Upload profile `{profile_name}` not found in settings"))?;
        let mut c = settings.rclone.clone();
        c.active_profile_id = Some(profile.id);
        c.auto_upload_converted = false;
        c
    } else {
        let remote_name = args
            .get("remote_name")
            .and_then(Value::as_str)
            .ok_or("Missing `remote_name` (or provide `profile_name`)")?
            .trim();
        if remote_name.is_empty()
            || remote_name.starts_with('-')
            || remote_name.contains([':', '/', '\\', ','])
            || remote_name.chars().any(char::is_whitespace)
        {
            return Err(format!(
                "Invalid `remote_name` `{remote_name}`: must be a configured rclone remote name (connection strings and paths are disallowed)."
            ));
        }
        RcloneConfig {
            remote_name: remote_name.to_string(),
            remote_path: args
                .get("remote_path")
                .and_then(Value::as_str)
                .unwrap_or(&settings.rclone.remote_path)
                .to_string(),
            bandwidth_limit: args
                .get("bandwidth_limit")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| settings.rclone.bandwidth_limit.clone()),
            auto_upload_converted: false,
            verify_checksum: args
                .get("verify_checksum")
                .and_then(Value::as_bool)
                .unwrap_or(settings.rclone.verify_checksum),
            upload_sidecars: args
                .get("upload_sidecars")
                .and_then(Value::as_bool)
                .unwrap_or(settings.rclone.upload_sidecars),
            sidecar_filter: settings.rclone.sidecar_filter.clone(),
            ..Default::default()
        }
    };
    if let Some(rp) = args.get("remote_path").and_then(Value::as_str) {
        cfg.remote_path = rp.to_string();
        if let Some(active_id) = cfg.active_profile_id
            && let Some(profile) = cfg.profiles.iter_mut().find(|p| p.id == active_id)
        {
            profile.remote_path = rp.to_string();
        }
    }
    if let Some(bw) = args.get("bandwidth_limit").and_then(Value::as_str) {
        cfg.bandwidth_limit = Some(bw.to_string());
    }
    if let Some(vc) = args.get("verify_checksum").and_then(Value::as_bool) {
        cfg.verify_checksum = vc;
    }
    if let Some(us) = args.get("upload_sidecars").and_then(Value::as_bool) {
        cfg.upload_sidecars = us;
    }
    let local_path = Path::new(local_str);
    if cfg.upload_sidecars && local_path.is_file() {
        for sidecar in amc_core::discover_sidecar_files_filtered(local_path, &cfg.sidecar_filter) {
            crate::policy::ensure_mcp_read_target_allowed(&sidecar, settings)?;
        }
    }
    let (remote, sidecars) =
        run_rclone_upload_with_sidecars(rclone, local_path, &cfg, cancel, |_| {})
            .map_err(|e| e.to_string())?;
    Ok(json!({
        "status": "done",
        "destination": remote,
        "sidecars_uploaded": sidecars,
    }))
}

pub(crate) fn handle_scene_optimize_media(
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    cancel: CancelFlag,
) -> Result<Value, String> {
    let input_str = args
        .get("input_path")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `input_path`")?;
    let input_path = Path::new(input_str);
    if !input_path.is_file() {
        return Err(format!("Input file does not exist: {}", input_path.display()));
    }

    let mut cfg = match args
        .get("preset")
        .and_then(Value::as_str)
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        None | Some("balanced") | Some("balanced_library") => {
            amc_core::SceneEncodeConfig::from_preset(amc_core::SceneEncodePreset::BalancedLibrary)
        }
        Some("archival") => {
            amc_core::SceneEncodeConfig::from_preset(amc_core::SceneEncodePreset::Archival)
        }
        Some("compact") => {
            amc_core::SceneEncodeConfig::from_preset(amc_core::SceneEncodePreset::Compact)
        }
        Some("hevc") | Some("x265") => {
            amc_core::SceneEncodeConfig::from_preset(amc_core::SceneEncodePreset::HevcBalanced)
        }
        Some("h264") | Some("x264") => {
            amc_core::SceneEncodeConfig::from_preset(amc_core::SceneEncodePreset::H264Compatible)
        }
        Some(other) => {
            return Err(format!(
                "Unknown scene preset `{other}` (expected archival, balanced, compact, hevc, or h264)"
            ));
        }
    };

    if let Some(codec_s) = args.get("codec").and_then(Value::as_str) {
        cfg.codec = match codec_s.to_ascii_lowercase().as_str() {
            "svtav1" | "av1" => amc_core::SceneCodec::SvtAv1,
            "x265" | "hevc" | "h265" => amc_core::SceneCodec::X265,
            "x264" | "h264" | "avc" => amc_core::SceneCodec::X264,
            other => return Err(format!("Unknown codec `{other}` (expected svtav1, x265, or x264)")),
        };
    }
    if let Some(cont_s) = args.get("container").and_then(Value::as_str) {
        cfg.container = match cont_s.to_ascii_lowercase().as_str() {
            "mkv" | "matroska" => amc_core::SceneContainer::Mkv,
            "mp4" => amc_core::SceneContainer::Mp4,
            other => return Err(format!("Unknown container `{other}` (expected mkv or mp4)")),
        };
    }
    let vmaf_t = args.get("vmaf_target").and_then(Value::as_f64);
    let ssim2_t = args.get("ssimulacra2_target").and_then(Value::as_f64);
    match (vmaf_t, ssim2_t) {
        (Some(v), Some(s)) => {
            cfg.metric = amc_core::QualityMetricTarget::Dual {
                vmaf_target: v,
                ssimulacra2_target: s,
            };
        }
        (Some(v), None) => {
            cfg.metric = amc_core::QualityMetricTarget::Vmaf { target: v };
        }
        (None, Some(s)) => {
            cfg.metric = amc_core::QualityMetricTarget::Ssimulacra2 { target: s };
        }
        (None, None) => {}
    }
    if let Some(agg_s) = args.get("aggregation").and_then(Value::as_str) {
        cfg.aggregation = match agg_s.to_ascii_lowercase().as_str() {
            "p5" | "percentile5" => amc_core::QualityAggregation::Percentile5,
            "mean" => amc_core::QualityAggregation::Mean,
            "hmean" | "harmonic" => amc_core::QualityAggregation::HarmonicMean,
            "min" => amc_core::QualityAggregation::Min,
            other => return Err(format!("Unknown aggregation `{other}` (expected p5, hmean, mean, or min)")),
        };
    }
    if let Some(v) = args.get("crf_min").and_then(Value::as_u64) {
        cfg.crf_min = v.min(63) as u8;
    }
    if let Some(v) = args.get("crf_max").and_then(Value::as_u64) {
        cfg.crf_max = v.min(63) as u8;
    }
    if let Some(v) = args.get("reference_crf").and_then(Value::as_u64) {
        cfg.reference_crf = v.min(63) as u8;
    }
    if let Some(s) = args.get("probe_preset").and_then(Value::as_str) {
        cfg.probe_preset = s.to_string();
    }
    if let Some(s) = args.get("final_preset").and_then(Value::as_str) {
        cfg.final_preset = s.to_string();
    }
    if let Some(v) = args.get("max_probes").and_then(Value::as_u64) {
        cfg.max_probes = v.clamp(1, 8) as u8;
    }
    if let Some(v) = args.get("film_grain").and_then(Value::as_u64) {
        cfg.film_grain = v.min(50) as u8;
    }
    if let Some(b) = args.get("preserve_hdr10").and_then(Value::as_bool) {
        cfg.preserve_hdr10 = b;
    }
    if let Some(s) = args.get("vmaf_model").and_then(Value::as_str) {
        cfg.vmaf_model = match s.to_ascii_lowercase().as_str() {
            "auto" => amc_core::VmafModelMode::Auto,
            "standard" | "1080p" => amc_core::VmafModelMode::Standard,
            "neg" => amc_core::VmafModelMode::StandardNeg,
            "4k" | "uhd" => amc_core::VmafModelMode::Uhd4k,
            other => return Err(format!("Unknown vmaf_model `{other}` (expected auto, standard, neg, or 4k)")),
        };
    }
    if let Some(v) = args.get("max_workers").and_then(Value::as_u64) {
        cfg.max_workers = v as usize;
    }

    let output_path = if let Some(explicit) = args.get("output_path").and_then(Value::as_str) {
        PathBuf::from(explicit)
    } else {
        let out_dir = args
            .get("output_dir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .or_else(|| Some(settings.output_dir.clone()));
        cfg.resolve_output_path(input_path, out_dir.as_deref())
    };
    ensure_mcp_write_target_allowed(&output_path, settings)?;

    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(settings.overwrite_existing);
    if output_path.exists() && !overwrite {
        return Err(format!(
            "Output file already exists (pass overwrite=true to replace): {}",
            output_path.display()
        ));
    }

    let outcome = amc_media::run_scene_encode(binaries, input_path, &output_path, &cfg, cancel, |_| {})
        .map_err(|e| e.to_string())?;

    Ok(json!({
        "status": "done",
        "output_path": outcome.output_path.display().to_string(),
        "stats": outcome.stats,
        "scenes": outcome.scenes,
    }))
}
