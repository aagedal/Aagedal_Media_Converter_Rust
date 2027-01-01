pub mod adjustments;
pub mod agent_jobs;
pub mod alignment;
pub mod analytics;
pub mod audio_routing;
pub mod av2;
pub mod av2_audio;
pub mod c2pa_display;
pub mod camera_card;
pub mod capture;
pub mod cinema;
pub mod cinema_validate;
pub mod command;
pub mod crop;
pub mod dcp_color;
pub mod dcp_essence;
pub mod downloads;
pub mod error_reasons;
pub mod filename;
pub mod group;
pub mod history;
pub mod i18n;
pub mod keyframes;
pub mod local_time;
pub mod loudness;
pub mod managed_tools;
pub mod marker_export;
pub mod merge;
pub mod metadata;
pub mod metadata_edit;
pub mod mxf_broadcast;
pub mod preset;
pub mod progress;
pub mod queue;
pub mod queue_order;
pub mod scene_encode;
pub mod screenshot;
pub mod settings;
pub mod shortcuts;
pub mod spectrum;
pub mod subtitle_ocr;
pub mod subtitle_routing;
pub mod subtitles;
pub mod transcription;
pub mod trim_editor;
pub mod upload;
pub mod waveform_envelope;
pub mod waveform_render;
pub mod word_aligners;
pub mod ytdlp_router;

pub use adjustments::{
    HdrTonemapAlgorithm, MediaAdjustments, ReplacementAudioMode, TargetFrameRate, VideoRotation,
    chained_atempo_filters,
};
pub use alignment::{AlignedWord, Wav2Vec2Vocab, ctc_forced_align_words};
pub use analytics::{
    AudioPeakInterval, AudioPeakReport, AudioPeakSample, AudioPhaseInterval, AudioPhaseReport,
    BitrateAnalysisReport, BitrateBucket, CombinedAnalyticsReport, VideoEvent, VideoEventKind,
    VideoEventReport, parse_audio_peak_output, parse_audio_phase_output,
    parse_bitrate_packets_json, parse_video_events_stderr,
};
pub use analytics::{
    AudioChannelLevel, AudioTruePeakResult, BITRATE_WINDOW_CHOICES, BitratePacket,
    automatic_bitrate_window, bitrate_window_choices,
};
pub use analytics::{
    AnalysisPresentation, AudioChannelPeakInterval, audio_peak_report_json, format_utc_iso8601,
    loudness_report_json, silence_report_json,
};
pub use analytics::{
    AudioPhaseScope, AudioPhaseWindows, PhaseEnergySums, PhaseScopeAccumulator,
    audio_phase_report_json,
};
pub use analytics::{
    QualityComparison, QualitySourceRange, QualityTiming, VmafModel, canonical_vmaf_model_key,
    quality_timing_warnings,
};
pub use audio_routing::{
    AudioChannelOperation, AudioRoutingConfig, AudioTrackEncoding, AudioTrackMcaOverride,
    AudioTrackRoute, ChannelDownmix,
};
pub use av2::{
    Av2AudioCodec, Av2BitDepth, Av2CommandPlan, Av2Container, Av2RateControl, Av2SegmentCommand,
    Av2SegmentPlan, Av2Settings, Av2SourceGeometry, Av2TrimPlan, IvfConcatResult, IvfError,
    IvfFrameRecord, IvfHeader, MatroskaAudioFrame, MatroskaAudioTrack, MatroskaAudioTrackInfo,
    MatroskaColorMetadata, MatroskaMetadata, MatroskaMuxError, MatroskaVideoFrame,
    MatroskaVideoTrack, build_av2_command, build_av2_segment_plan,
    build_av2_waveform_avmenc_args, concatenate_ivf_segments, detect_ivf_keyframe_indices,
    parse_ivf_header, parse_ivf_header_file, scan_ivf_frame_records, write_matroska_from_frames,
    write_matroska_from_ivf,
};
pub use av2_audio::{
    AacAdtsTrack, Av2MemoryPressure, Av2MemorySnapshot, OggOpusTrack, Sha256Hasher,
    aac_channel_count, apply_audio_packet_timing, extract_matroska_discard_padding,
    opus_packet_duration_samples, parse_aac_adts, parse_ogg_opus, sha256_file_hex, sha256_hex,
};
pub use camera_card::{
    CameraCardKind, CardClipEntry, CardGroupingMode, P2Clip, P2Shot, ProposedCardGroup,
    detect_camera_card_kind, extract_recording_time_display, extract_recording_timestamp,
    group_p2_clips_into_shots, is_camera_card_directory, is_removable_media_path, natural_cmp,
    parse_iso8601_date, parse_iso8601_time_display, parse_p2_clip_xml, preview_card_output_names,
    propose_card_groups, sorted_for_import, validate_card_name,
};
pub use capture::{
    CaptureAudioCodec, CaptureAudioDevice, CaptureBackend, CaptureColorSpace, CaptureDisplay,
    CaptureFrameRate, CapturePreset, CaptureQuality, CaptureRegion, CaptureRequest,
    CaptureSettings, ScheduledCapture, ScheduledCaptureQueue, generate_capture_output_path,
    generate_screenshot_output_path, parse_wall_clock_hhmm_to_delay_secs,
};
pub use capture::{
    CaptureAspectLock, format_wall_clock_hhmm, gsr_app_inverse_source, format_wall_clock_with_day, minute_start,
};
pub use ytdlp_router::{STREAM_WAIT_KEEP_AWAKE_LEAD_SECS, download_keeps_system_awake};
pub use ytdlp_router::{
    PostVideo, TWITTER_VIDEO_INDEX_QUERY, instagram_playlist_index, is_instagram_post_url,
    is_twitter_post_url, post_needs_picker, post_videos_from_json, twitter_has_attachment_index,
    twitter_selected_index, twitter_source_url,
};
pub use cinema::{DcpScalingMode, ImfColorEncoding, ImfFrameRate, ImfResolution};
pub use cinema::{
    DcpConfig, DcpContentKind, DcpItemMetadata, DcpResolution, ImageSequenceFormat,
    ImageSequenceImport, ImfConfig, ImfContentKind, ImfCplParams, ImfItemMetadata, ImfProfile,
    Sha1Hasher, SmptePackageAsset, build_assetmap_xml, build_assetmap_xml_with_issuer,
    build_cpl_xml, build_cpl_xml_full, build_cpl_xml_with_aspect, build_cpl_xml_with_metadata,
    build_imf_cpl_xml, build_pkl_xml, build_pkl_xml_with_metadata, build_volindex_xml,
    detect_image_sequence, sha1_base64,
};
pub use cinema_validate::{
    DcpCompositionSummary, DcpValidationIssue, DcpValidationReport, DcpValidationSeverity,
    ImfPackageSummary, ImfTrackSummary, ImfValidationReport, parse_imf_package,
    validate_dcp_directory, validate_dcp_directory_with_progress, validate_imf_package,
};
pub use command::{
    CommandExtras, FfmpegCommand, FfmpegCommandBuilder, MATTE_EXTRACTION_FILTER, TrimPlan,
    matte_output_options, matte_sidecar_command, matte_sidecar_path, output_keeps_alpha,
    resolve_output_path, resolve_output_path_with_comment, resolve_output_path_with_processing,
    resolve_output_path_with_template, sanitize_ffmpeg_channel_layout, shell_quote_arg,
    unique_matte_sidecar_path,
};
pub use crop::{CropAspectPreset, CropEditor, CropHandle, CropRect, crop_output_size};
pub use dcp_color::{
    DCI_GAMMA, DCI_NORMALIZATION, DEFAULT_LUT_SIZE, REC709_TO_XYZ, SOURCE_GAMMA,
    dcp_lut_filter_chain, ensure_dcp_lut_file, escape_ffmpeg_filter_path, generate_dcp_cube_lut,
    rec709_to_dci_xyz_prime,
};
pub use dcp_essence::{
    J2kCodestreamInfo, MxfEssenceError, MxfEssenceInfo, MxfEssenceKind, decode_ber_length,
    inspect_mxf_essence, inspect_mxf_essence_header,
};
pub use downloads::{
    DOWNLOAD_HISTORY_MAX_ITEMS, DownloadHistoryEntry, DownloadHistoryStore, DownloadRequestOptions,
    DownloadSection, ScheduledDownloadItem, ScheduledDownloadQueue,
};
pub use error_reasons::{
    clean_ffmpeg_error_message, extract_avmdec_error_reason, extract_avmenc_error_reason,
    extract_ffmpeg_error_reason, extract_wrapper_error_reason, truncate_for_display,
};
pub use filename::{
    DEFAULT_FILENAME_TEMPLATE, FileNameProcessingSettings, SpecialCharRemovalMode,
    render_filename_stem, render_filename_stem_full, render_filename_stem_with_comment,
    sanitize_output_stem,
};
pub use filename::{DateTimeParts, format_date_pattern};
pub use group::{EncodingGroup, EncodingGroupId, GroupSortMode};
pub use history::{
    CategoryStatsRow, EncodeHistoryEntry, EncodeHistoryStore, EncodeOutcome, EncodeSourceFacts,
    EncodeStatistics, LastSessionSnapshot, MonthlyRollup, PresetStatsRow, SavedEncodingGroup,
    SavedQueueItem, StatisticsPeriod, StatisticsTimelineBucket, SyncedHistoryDevice,
    format_utc_timestamp, local_history_device_identity, now_utc_secs, relink_sibling_paths,
};
pub use i18n::{UiKey, UiLanguage, tr};
pub use keyframes::{KeyframeIndex, parse_keyframe_timestamps};
pub use local_time::{local_utc_offset_at, local_wall_to_utc};
pub use loudness::{
    LoudnessConfig, LoudnessMeasurement, LoudnessTarget, LoudnessTimelineSample,
    MediaAnalysisReport, PlaybackLoudnessMeter, PlaybackLoudnessSnapshot, PsnrSummary,
    QualityFrameSample, SilenceInterval, VideoQualityMetrics, downsample_loudness_timeline,
    downsample_quality_frames, parse_ebur128_timeline_stderr, parse_loudnorm_json,
    parse_psnr_details_stderr, parse_psnr_stats_file, parse_psnr_stderr,
    parse_silencedetect_stderr, parse_ssim_stats_file, parse_ssim_stderr,
    parse_ssimulacra2_score, parse_vmaf_json_frames, parse_vmaf_stderr, parse_xpsnr_stderr,
    suggest_non_silent_trim, summarize_ssimulacra2_scores,
};
pub use loudness::{
    AudioLevelSample, LoudnessReading, downsample_audio_levels, parse_astats_level_log,
    parse_loudness_readings,
};
pub use marker_export::{
    ExportMarkerRecord, MarkerExportFormat, collect_timeline_markers, export_timeline_markers,
    format_edl_timecode, non_overwriting_cuts_edl_path,
};
pub use merge::{
    ClipConformanceDiff, ConformanceReport, ConformanceTarget, MergeClip, MergeCompatibility,
    MergeMode, MergePlan, MergePlanError, MergeResolution, MergeTransition, StitchingTimeline,
    TimelineEditHistory, TimelineLocation, TimelineMarker, analyze_conformance,
    build_clip_conformance_command, build_clip_conformance_command_with_hw,
    check_stream_copy_compatibility,
};
pub use amc_metadata::{
    AscCdl, C2paAction, C2paClaim, C2paData, C2paIngredient, C2paManifest, C2paSignatureInfo,
    C2paThumbnail, C2paTrainingPermission, CameraMetadata, XmpData,
};
pub use c2pa_display::{
    C2paDisplayField, c2pa_declares_generative_ai, c2pa_display_rows, c2pa_display_value,
};
pub use metadata::{
    AttachmentStream, AudioStream, C2paStatus, Chapter, DataStream, FrameRate, HdrInfo,
    MediaMetadata, MetadataCompareRow, MetadataDiffRow, Ratio, SubtitleStream, VideoStream,
    format_bitrate, format_bytes, format_duration, format_timecode, pixel_format_has_alpha,
};
pub use metadata::{
    audio_stream_summary, filter_comparison_rows, subtitle_stream_summary, video_stream_summary,
};
pub use metadata::language_name;
pub use metadata::{
    TimecodeEntry, TimecodeSource, format_local_date_time, parse_iso8601_epoch,
};
pub use metadata_edit::{
    MetadataEdits, MetadataSidecarFormat, TimecodeMode, format_frames_to_timecode,
    is_drop_frame_rate, offset_timecode_by_seconds, parse_timecode_jump, parse_timecode_to_frames,
    render_metadata_plain_text, render_metadata_report_html, render_metadata_sidecar,
    sidecar_path_for, step_timecode, validate_timecode, validate_timecode_with_fps,
};
pub use mxf_broadcast::{
    FrameCrcPacket, McaChannelDefaults, McaInputStream, McaStandardAudioElement,
    McaStandardSoundfield, StreamCopyEndCut, build_mca_labels_file,
    build_mca_labels_file_with_defaults, compute_mxf_temporal_offsets,
    find_clean_stream_copy_end_cut, parse_framecrc_packets, renumber_mxf_mpeg2_first_gop,
    write_mxf_index_temporal_offsets,
};
pub use subtitle_routing::{
    SUBTITLE_LANGUAGES, SubtitleRoutingConfig, SubtitleTrackRoute, SubtitleTrackSource,
    infer_language_from_subtitle_filename, iso_to_whisper_language, language_display_name,
    next_subtitle_language_iso639_2, normalize_subtitle_language_iso639_2, whisper_to_iso639_2,
};
pub use subtitles::{
    SubtitleAttachment, SubtitleAttachmentPlan, SubtitleBurnPosition, SubtitleBurnStyle,
    SubtitleConversionMethod, SubtitleMappingPlan, SubtitleMode, SubtitleSrtMethod,
    SubtitleSrtOwnershipEntry, SubtitleSrtOwnershipLedger, is_bitmap_subtitle_codec,
};
pub use transcription::{
    SILERO_VAD_DOWNLOAD_URL, SILERO_VAD_MODEL_FILENAME, SpeakerSegment, SubtitleCue,
    SubtitleCueBuilder, SubtitleSpeakerStyle, TranscriptFormat, TranscriptScript,
    TranscriptSegment, TranscriptWord, WHISPER_LANGUAGES, WhisperConfig, WhisperModel,
    assign_speaker_segments_to_words, assign_speakers_to_words, build_ffmpeg_whisper_filter,
    build_ffmpeg_whisper_filter_with_options, build_ffmpeg_whisper_filter_with_vad,
    build_whisper_cpp_args, build_whisper_cpp_args_with_vad,
    format_srt, format_srt_timestamp, format_srt_wrapped, format_txt, format_vtt,
    format_vtt_timestamp, format_vtt_wrapped, parse_diarization_auto, parse_diarization_json,
    parse_diarization_rttm, parse_srt, words_from_segments, wrap_subtitle_lines,
};
pub use upload::{
    AWS_S3_REGIONS, FileZillaImportStatus, FileZillaServer, FileZillaSite, RcloneConfig,
    UploadBackendType, UploadProfile, UploadSidecarFilter, UploadSidecarKind,
    classify_sidecar_kind, decode_filezilla_remote_dir, discover_sidecar_files,
    discover_sidecar_files_filtered, parse_filezilla_sitemanager_xml, parse_filezilla_sites,
};
pub use preset::{
    AnimatedStillFormat, AnimatedStillOptions, AudioBitrate, AudioOnlyFormat, Av1Tune,
    AvcIntraAudioChannels, AvcIntraClass, CineFormProfile, CineFormQuality, CodecAudioFormat,
    CodecContainer, CodecQualityLevel, CodecResolutionLimit, CustomPresetSlot, DnxHrContainer,
    DnxHrProfile, EncodingSpeed, ExportPreset, HardwareAccel, MxfWrapperMode, PresetOptions,
    ProResProfile, ProxyCodec,
    ProxyResolutionLimit, StreamCopyContainer, TvFramerateMode, TvResolutionLimit, Vp9BitDepth,
    Vp9Container, Vp9Speed, WavBitDepth, WaveformColor, WaveformResolution, WaveformStyle,
    XdcamAudioChannels, XdcamFormat, parse_hex_rgb, parse_preset_name, parse_shell_args,
};
pub use preset::{AudioOnlyMp4Codec, WAVEFORM_SHORT_EDGES, WaveformAspectRatio, WebCodecSettings};
pub use progress::{FfmpegProgress, FfmpegProgressParser, FrameStallTracker, parse_ffmpeg_out_time};
pub use queue::{
    ConversionStatus, FollowUpStatus, QueueDownloadState, QueueItem, QueueItemId,
    QueueQuickFileKind, QueueState,
};
pub use scene_encode::{
    CrfHistogramBin, CrfSearchDecision, CrfSearchState, CrfSelection, HdrColorParams,
    QualityAggregation, QualityMetricTarget, SceneAudioPolicy, SceneBatchItem, SceneBatchStatus,
    SceneClassification, SceneCodec, SceneContainer, SceneEncodeConfig, SceneEncodePreset,
    SceneOptimizationStats, SceneProbePoint, SceneResult, SceneSegment, SceneSourceInfo,
    VmafModelMode, aggregate_frame_scores, build_scene_concat_mux_args, build_scene_encode_args,
    build_scene_extract_args, build_scene_vmaf_args, compute_scene_optimization_stats,
    format_scene_stats_csv, format_scene_stats_markdown, plan_scenes_from_cuts,
    recommended_scene_workers, score_harmonic_mean, score_percentile,
};
pub use screenshot::{
    AudioMeterSample, AudioMeterTrack, MAX_METER_CHANNELS, METER_FLOOR_DB, ScreenshotAlphaHandling,
    ScreenshotFormat, ScreenshotSettings, db_to_meter_fraction, generate_frame_screenshot_path,
    meter_channel_labels,
};
pub use settings::{
    AnalyticsAutoExportFormat, AppSettings, CURRENT_SETTINGS_SCHEMA_VERSION, CommentDateFormat,
    CommentSettings, McpClientKind, OutputDestinationSettings, OutputSubfolderMode,
    PackageMetadataSettings, PlayerTimecodeDisplayMode, PostConversionSettings,
    PreviewCacheCleanupPolicy, RemoteSettingsSnapshot, SETTINGS_SYNC_FILE_NAME, SettingsSyncOutcome, UpdateCheckFrequency, WatchFolderDurationUnit,
    YtDlpCookieSource, YtDlpFilenameRestrictionMode, YtDlpQuality, atomic_write_string,
    default_capture_dir,
};
pub use shortcuts::{
    KeyBinding, ShortcutCommand, ShortcutExportFile, ShortcutMap, ShortcutPreset, ShortcutScope,
    ShortcutSlot, map_non_latin_key_to_us, normalize_key,
};
pub use shortcuts::{BUILT_IN_SHORTCUT_PRESET_NAME, ShortcutCategory, ShortcutPresetLibrary};
pub use spectrum::{
    AudioFrequencyAnalyzer, AudioSpectrumFrame, AudioSpectrumTrack, FrequencyDistribution,
    SPECTRUM_BANDS,
};
pub use subtitle_ocr::{
    BitmapSubtitleFormat, BitmapSubtitleFrame, BitmapSubtitleTrack, SubtitleOcrConfig,
    SubtitleOcrParseError, cleanup_ocr_text, is_non_text_tesseract_model, parse_pgs_sup,
    parse_vobsub_idx_sub, tesseract_language_display_name,
};
pub use trim_editor::TrimEditor;
pub use waveform_envelope::{
    EnvelopeColumn, EnvelopeLayout, EnvelopePeak, StreamingWaveformEnvelope, WaveformAmplitudeScale,
    WaveformEnvelope, envelope_columns,
};
pub use waveform_render::{
    BgraCanvas, NativeWaveformRenderConfig, Rgb, WaveformAnimationState,
    render_simulated_waveform_preview_rgba, render_waveform_frame,
    render_waveform_frame_with_background, simulated_preview_magnitudes,
};
pub use ytdlp_router::{
    SUPPORTED_YTDLP_RS_SITES, YTDLP_RS_AUDIO_NO_FFPROBE_MIN_VERSION,
    YTDLP_RS_DAILYMOTION_MIN_VERSION, YTDLP_RS_IGNORE_NO_FORMATS_MIN_VERSION,
    YTDLP_RS_LIVE_RECORDING_MIN_VERSION, YTDLP_RS_SESSION_FAILURE_LIMIT, YtDlpDownloadOptions,
    YtDlpEngine, YtDlpEngineDecision, YtDlpEngineFailureMemory, YtDlpOperation,
    YtDlpPreviewStream, YtDlpSite, decide_ytdlp_engine, is_private_or_local_url, site_for_url,
    version_is_at_least, ytdlp_leftover_stem,
};

/// Shared `serde(default = "crate::default_true")` helper used across `amc-core` config structs.
pub(crate) fn default_true() -> bool {
    true
}

/// Shared XML attribute/text escaping helper used by SMPTE package and marker exporters.
pub(crate) fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
