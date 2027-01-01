pub mod analytics;
pub mod av2;
pub mod binaries;
pub mod bmx;
pub mod camera_card;
pub mod capture;
pub mod credentials;
pub mod cinema;
pub mod converter;
pub mod diagnostics;
pub mod filmstrip;
pub mod keyframes;
pub mod merge;
pub mod mpv;
pub mod pipeline;
pub mod probe;
pub mod scene_encode;
pub mod screenshot;
pub mod subtitle_ocr;
pub mod system;
pub mod thumbnail;
pub mod managed_tool_store;
pub mod tool_download;
pub mod transcription;
pub mod upload;
pub mod watch_folder;
pub mod wav2vec2;
pub mod waveform;
pub mod word_aligners;
pub mod ytdlp;

pub use analytics::{
    AnalyticsError, LoudnessAudioSelector, QualityMetricsSelection, analyze_audio_peaks,
    analyze_audio_phase, analyze_bitrate, analyze_bitrate_stream, analyze_loudness,
    analyze_loudness_with_selector, detect_silence, detect_video_events,
    detect_video_events_with_options, ffmpeg_supports_filter, measure_ssimulacra2_frames,
    measure_video_quality, measure_video_quality_extended, measure_video_quality_with_selection,
};
pub use analytics::{
    analyze_audio_peaks_with_options, analyze_audio_peaks_with_selector,
    analyze_audio_phase_with_selector,
    detect_silence_with_selector, detect_video_events_with_thumbnails,
};
pub use analytics::{ffmpeg_supports_vmaf_model, resolve_vmaf_model};
pub use av2::{
    Av2RecoveryStore, Av2RunError, extract_av2_audio_tracks, read_system_memory_snapshot,
    run_av2_conversion,
};
pub use binaries::{
    FfmpegCapabilities, MediaBinaries, managed_tools_dir, probe_ffmpeg_capabilities,
    probe_tool_version, resolve_bundled_or_system_binary, resolve_mcp_server_binary,
    resolve_silero_vad_model, resolve_tool_alongside,
};
pub use bmx::{
    BmxError, MxfInspectSummary, inspect_mxf, parse_bmx_progress_line, parse_mxf2raw_info,
    rewrap_mxf_in_place, rewrap_mxf_in_place_with_mca, transwrap_mxf, transwrap_mxf_with_mca,
};
pub use camera_card::{
    CameraCardError, CameraCardScanResult, MountedCardVolume, detect_mounted_camera_cards,
    detect_mounted_cards_in_roots, prepare_p2_shot, probe_card_entries, scan_camera_card,
};
pub use credentials::{
    UploadSecretKind, hydrate_upload_secrets, persist_upload_secrets, removed_upload_profiles,
};
pub use capture::{
    CAPTURE_METER_FLOOR_DB, CaptureAudioLevels, CaptureCapabilities, CaptureCompleted,
    CaptureError, CaptureLevelMonitor, CaptureMeterSource, ScreenCaptureSession,
    capture_meter_command, capture_preview_png,
    discover_audio_apps, discover_audio_devices, discover_capture_displays,
    parse_gsr_application_audio, parse_gsr_monitors,
    parse_hyprctl_monitors_json, parse_pactl_sources, parse_slurp_region, parse_xrandr_monitors,
    pick_region_interactive, take_screenshot_to_file,
};
pub use cinema::{
    run_dcp_package, run_image_sequence_export, run_image_sequence_export_full,
    run_image_sequence_export_with_options, run_imf_package,
};
pub use converter::{
    CancelFlag, ConversionError, ConversionEvent, prepare_recursive_generation_dir,
    probe_stream_copy_clean_end_cut, recursive_generation_output_path, run_conversion,
};
pub use diagnostics::{
    McpSelfTestReport, ModelDiagnostic, ReleaseUpdateCheck, ToolDiagnostic, available_disk_bytes,
    check_latest_github_release, diagnose_libmpv, diagnose_tool, format_diagnostics_report,
    inspect_binary_architecture, inspect_binary_architecture_for_host, is_newer_release_version,
    model_file_is_available, probe_mcp_server, run_model_diagnostics, run_tool_diagnostics,
};
pub use filmstrip::{FilmstripError, extract_filmstrip_png};
pub use keyframes::{KeyframeProbeError, probe_keyframes};
pub use merge::{
    MergeError, MergeRunOptions, run_conformance_merge, run_conformance_merge_with_options,
    run_merge, run_merge_reporting, run_merge_with_bmx, run_merge_with_options,
};
pub use mpv::{
    MpvError, MpvFrame, MpvPlayer, MpvState, init_c_numeric_locale, probe_libmpv_library_path,
};
pub use pipeline::{
    ConversionExecTools, ConversionJob, ConversionJobError, ConversionJobOutcome, ConversionPhase,
    MxfPostProcessResult, StandaloneHistoryRecord, apply_post_encode_mxf_processing,
    apply_post_encode_mxf_processing_with_mca_defaults, av2_source_geometry_from_metadata,
    build_dcp_config, build_imf_config, build_mxf_mca_labels_for_output,
    build_mxf_mca_labels_for_output_with_defaults, effective_output_target, execute_conversion_job,
    execute_conversion_job_with_phase, measure_path_bytes, native_waveform_config_from_options,
    preset_is_directory_output, preset_supports_two_pass_loudness, probe_with_native_fallback,
    record_standalone_encode_outcome, write_metadata_sidecar_if_enabled,
};
pub use probe::{
    ProbeError, detect_c2pa_presence, enrich_with_native_metadata, extract_container_attachment,
    probe_file, probe_file_native, probe_file_with_bmx,
};
pub use scene_encode::{
    SceneEncodeError, SceneEncodeEvent, SceneEncodeOutcome, SceneRecoveryStore,
    check_scene_encode_preflight, detect_scene_cuts_with_progress, ffmpeg_supports_encoder,
    probe_source_for_scene_encode, run_scene_encode, run_scene_encode_with_recovery_root,
};
pub use screenshot::{
    ScreenshotError, build_pinned_channel_pan_filter, capture_frame_screenshot,
    extract_audio_meter_track, extract_audio_meter_track_for_stream,
    extract_audio_meter_track_with_channels, extract_audio_spectrum_track,
    extract_audio_spectrum_track_for_stream, extract_playback_lufs_timeline,
    extract_playback_lufs_timeline_for_stream,
};
pub use subtitle_ocr::{
    SubtitleOcrError, SubtitleOcrProgress, SubtitleOcrResult, encode_frame_for_ocr_png,
    find_tesseract_tessdata_dir, is_valid_tesseract_language, list_bitmap_subtitle_tracks,
    list_tesseract_languages,
    map_stream_language_to_tesseract, run_bitmap_subtitle_ocr, tesseract_version_string,
    user_tesseract_tessdata_dir,
};
pub use system::{
    CompletedOutputLedger, CompletedOutputMarker, GrowingRecordingRegistry, PowerAssertionGuard,
    PreviewCacheCleanupReport, apply_preview_cache_policy, apply_preview_cache_policy_in_dir,
    check_conversion_preflight, clear_preview_cache, generate_chime_wav, measure_dir_bytes,
    measure_preview_cache_bytes, move_to_trash, play_completion_sound, preview_cache_dir,
    send_desktop_notification,
};
pub use thumbnail::{ThumbnailError, extract_frame_png_at, extract_thumbnail_png};
pub use tool_download::{
    ManagedTool, ManagedToolInstallResult, ManagedToolRelease, ManagedToolSnapshot,
    ToolDownloadError, ToolDownloadProgress, download_managed_tool, download_url_for,
    ensure_ytdlp_and_deno, is_app_managed, latest_managed_tool_release, managed_tool_snapshot,
    prepare_managed_tools, remove_managed_tool, run_scheduled_managed_tool_update,
    set_managed_tool_pin,
};
pub use transcription::{
    SubtitleEmbedTrack, TranscriptionError, TranscriptionResult, WhisperModelStatus,
    WhisperProgress, delete_all_whisper_models, delete_whisper_model, download_whisper_model,
    embed_subtitle_into_video, embed_subtitles_into_video, extract_whisper_wav,
    extract_whisper_wav_track, ffmpeg_supports_whisper, find_local_whisper_model,
    find_local_whisper_model_by_variant, list_installed_whisper_models, parse_ffmpeg_time_secs,
    parse_whisper_progress_line, run_transcription, subtitle_embed_codec_for_video,
    total_whisper_models_bytes, whisper_models_dir,
};
pub use upload::{
    RcloneProgress, UploadError, build_profile_rclone_env, import_filezilla_server_to_rclone,
    list_rclone_remotes, parse_rclone_stats_line, run_rclone_upload,
    run_rclone_upload_with_sidecars, test_rclone_connection,
};
pub use watch_folder::{
    LedgerEntry, OutputCleanupReport, PendingWatchFile, WatchFolderScanner, WatchPollOptions,
    cleanup_old_outputs, cleanup_old_outputs_with_ledger, is_supported_media_file,
};
pub use wav2vec2::{
    Wav2Vec2Error, Wav2Vec2ForCtc, Wav2Vec2ModelConfig, align_segments_with_wav2vec2,
    align_segments_with_wav2vec2_track, extract_f32_mono_16k, extract_f32_mono_16k_track,
    find_local_wav2vec2_model, is_valid_wav2vec2_model_dir,
};
pub use waveform::{
    WAVEFORM_ENVELOPE_SAMPLE_RATE, WaveformError, decode_waveform_envelopes, extract_waveform_png,
    extract_waveform_png_for_channel,
    extract_waveform_png_for_channel_scaled, extract_waveform_png_for_stream_channels,
    extract_waveform_png_for_stream_scaled, extract_waveform_png_with_scale,
    render_native_waveform_av2, render_native_waveform_video,
    render_native_waveform_video_with_background,
};
pub use word_aligners::{
    delete_word_aligner, download_word_aligner, install_word_aligner_from_folder,
    installed_word_aligner_for_language, installed_word_aligners, is_word_aligner_installed,
    word_aligner_dir, word_aligners_dir,
};
pub use ytdlp::{
    PlaylistEntryUnavailability, YtDlpError, YtDlpInspectResult, YtDlpPlaylistEntry, YtDlpProgress,
    build_ytdlp_args, build_ytdlp_args_with_cookies, build_ytdlp_args_with_options,
    cleanup_failed_ytdlp_leftovers, fetch_remote_thumbnail_bytes, inspect_ytdlp_url,
    inspect_ytdlp_url_routed, inspect_ytdlp_url_routed_with_options,
    inspect_ytdlp_url_routed_with_policy, parse_ytdlp_inspect_json,
    parse_ytdlp_progress_line, run_download, run_download_routed, run_download_routed_with_options,
    run_download_routed_with_policy, run_download_with_cookies, run_download_with_options,
    snapshot_download_dir, ytdlp_rs_failure_memory,
};
pub use ytdlp::{
    YtDlpDownloadOutcome, YtDlpStopLevel, YtDlpStopSignal, YtDlpUpcomingStream,
    fetch_post_videos, fetch_upcoming_stream_start, parse_upcoming_stream_json,
    is_stream_not_started_error, parse_already_downloaded, recover_stopped_partial,
    run_download_routed_with_control, short_failure_reason,
};
