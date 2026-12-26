mod analytics;
mod inspect;
mod packages;
mod workflows;

use crate::convert::{handle_convert_media, handle_plan_conversion, handle_submit_conversion};
use crate::jobs::{
    handle_cancel_job, handle_get_job, handle_list_jobs, handle_wait_for_job, server_shutdown_flag,
};
use amc_core::AppSettings;
use amc_media::MediaBinaries;
use serde_json::Value;

pub(crate) fn dispatch_tool(
    name: &str,
    args: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Result<Value, String> {
    let cancel = server_shutdown_flag();
    match name {
        // Conversion planning, execution, and async job lifecycle
        "plan_conversion" => handle_plan_conversion(args, settings, binaries),
        "convert_media" => handle_convert_media(args, settings, binaries, cancel),
        "submit_conversion" => handle_submit_conversion(args, settings, binaries),
        "get_job" => handle_get_job(args),
        "list_jobs" => handle_list_jobs(),
        "cancel_job" => handle_cancel_job(args),
        "wait_for_job" => handle_wait_for_job(args, cancel),

        // Inspection, metadata, system status, and library/cache utilities
        "list_presets" => inspect::handle_list_presets(args, settings),
        "check_binaries" => inspect::handle_check_binaries(settings, binaries),
        "diagnose_tools" => inspect::handle_diagnose_tools(settings, binaries),
        "inspect_mxf" => inspect::handle_inspect_mxf(args, binaries),
        "rewrap_mxf" => inspect::handle_rewrap_mxf(args, settings, binaries, cancel),
        "probe_media" | "inspect_media" => inspect::handle_probe_media(args, binaries),
        "inspect_native_metadata" => inspect::handle_inspect_native_metadata(args),
        "write_mp4_xmp" => inspect::handle_write_mp4_xmp(args),
        "compare_media_metadata" => inspect::handle_compare_media_metadata(args, binaries),
        "inspect_mxf_essence" => inspect::handle_inspect_mxf_essence(args),
        "inspect_ivf" => inspect::handle_inspect_ivf(args),
        "list_keyframes" => inspect::handle_list_keyframes(args, binaries),
        "capture_screenshot" => inspect::handle_capture_screenshot(args, settings, binaries),
        "scan_camera_card" => inspect::handle_scan_camera_card(args, binaries),
        "get_settings" => inspect::handle_get_settings(settings),
        "get_encode_history" => inspect::handle_get_encode_history(args),
        "cleanup_old_outputs" => inspect::handle_cleanup_old_outputs(args, settings),
        "cleanup_preview_cache" => inspect::handle_cleanup_preview_cache(args),
        "get_app_status" => inspect::handle_get_app_status(settings, binaries),
        "list_media" => inspect::handle_list_media(args, settings),

        // Media analysis & QC
        "analyze_loudness" => analytics::handle_analyze_loudness(args, binaries, cancel),
        "detect_silence" => analytics::handle_detect_silence(args, binaries, cancel),
        "measure_video_quality" => analytics::handle_measure_video_quality(args, binaries, cancel),
        "analyze_bitrate" => analytics::handle_analyze_bitrate(args, binaries, cancel),
        "analyze_audio_peaks" => analytics::handle_analyze_audio_peaks(args, binaries, cancel),
        "analyze_audio_phase" => analytics::handle_analyze_audio_phase(args, binaries, cancel),
        "detect_video_events" => analytics::handle_detect_video_events(args, binaries, cancel),
        "export_markers" => analytics::handle_export_markers(args),

        // Cinema packages, merging, and waveform rendering
        "validate_dcp" => packages::handle_validate_dcp(args),
        "inspect_imf" => packages::handle_inspect_imf(args),
        "validate_imf" => packages::handle_validate_imf(args),
        "merge_clips" => packages::handle_merge_clips(args, settings, binaries, cancel),
        "analyze_merge_conformance" => packages::handle_analyze_merge_conformance(args, binaries),
        "conformance_merge_clips" => {
            packages::handle_conformance_merge_clips(args, settings, binaries, cancel)
        }
        "render_waveform_video" => packages::handle_render_waveform_video(args, binaries, cancel),

        // Web downloads, transcription/OCR/subtitles, and cloud uploads
        "download_url" => workflows::handle_download_url(args, settings, binaries, cancel),
        "inspect_url" => workflows::handle_inspect_url(args, settings, binaries),
        "route_download_url" => workflows::handle_route_download_url(args, settings, binaries),
        "transcribe_media" => workflows::handle_transcribe_media(args, settings, binaries, cancel),
        "align_transcript" => workflows::handle_align_transcript(args, settings, binaries, cancel),
        "ocr_bitmap_subtitles" => {
            workflows::handle_ocr_bitmap_subtitles(args, settings, binaries, cancel)
        }
        "format_subtitle_cues" => workflows::handle_format_subtitle_cues(args),
        "embed_subtitles" => workflows::handle_embed_subtitles(args, binaries, cancel),
        "list_rclone_remotes" => workflows::handle_list_rclone_remotes(binaries),
        "upload_rclone" => workflows::handle_upload_rclone(args, settings, binaries, cancel),
        "scene_optimize_media" => {
            workflows::handle_scene_optimize_media(args, settings, binaries, cancel)
        }

        other => Err(format!("Unknown tool: {other}")),
    }
}
