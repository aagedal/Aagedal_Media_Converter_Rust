use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::OnceLock;

pub(crate) fn is_known_tool_name(name: &str) -> bool {
    static KNOWN_TOOLS: OnceLock<HashSet<String>> = OnceLock::new();
    let set = KNOWN_TOOLS.get_or_init(|| {
        tool_definitions()
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
            .collect()
    });
    set.contains(name)
}

pub(crate) fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_presets",
            "description": "List agent-exposed export presets supported by Aagedal Media Converter (set include_all=true to also inspect GUI-only presets).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_all": { "type": "boolean", "description": "Include GUI-only presets (LosslessFfv1, Custom1..10) for inspection." }
                }
            }
        },
        {
            "name": "check_binaries",
            "description": "Report discovered local paths and capabilities for ffmpeg, ffprobe, bmxtools (raw2bmx, bmxtranswrap, mxf2raw), mpv, yt-dlp, whisper, rclone, af_whisper, and libvmaf.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "inspect_mxf",
            "description": "Inspect broadcast MXF metadata (operational pattern, SMPTE ULs, AS-11, start timecode, track layout) using bundled BBC mxf2raw.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to an MXF file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "rewrap_mxf",
            "description": "Rewrap an MXF file into a broadcast-compliant flavor (op1a, rdd9, as11op1a, avid, imf) using BBC bmxtranswrap.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Absolute path to the source MXF file." },
                    "output_path": { "type": "string", "description": "Destination MXF path (or omit to rewrap in-place)." },
                    "clip_type": { "type": "string", "description": "op1a, rdd9, as11op1a, avid, or imf (default op1a)." },
                    "timecode": { "type": "string", "description": "Optional start timecode (HH:MM:SS:FF)." },
                    "clip_name": { "type": "string", "description": "Optional MXF clip name." }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "list_rclone_remotes",
            "description": "List configured rclone remotes available for cloud upload.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "probe_media",
            "description": "Inspect a media file with ffprobe (or pure-Rust fallback) enriched with native C2PA, Sony NRT camera, and XMP metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the media file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "inspect_native_metadata",
            "description": "Pure-Rust, zero-subprocess media metadata inspector (ported from SwiftMediaMetadata). Extracts container tracks, C2PA Content Credentials (JUMBF/CBOR/COSE), Sony NonRealTimeMeta (RDD-18) camera & ASC CDL metadata, EXIF, and XMP.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to a video, audio, image, or sidecar file." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "write_mp4_xmp",
            "description": "Losslessly write or update an XMP metadata packet inside an MP4/MOV/M4V file via an ISO-BMFF XMP uuid box without re-muxing or shifting mdat offsets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the MP4/MOV/M4V file." },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "creator": { "type": "string" },
                    "rights": { "type": "string" },
                    "keywords": { "type": "array", "items": { "type": "string" } },
                    "rating": { "type": "integer", "description": "Star rating (0-5)." },
                    "digital_source_type": { "type": "string", "description": "IPTC DigitalSourceType URI." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "convert_media",
            "description": "Convert a media file using a preset with optional trim, crop, 2-pass EBU R128 loudness normalization, metadata/timecode edits, and subtitle mux/burn-in.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string", "description": "Optional output directory (defaults to AppSettings.output_dir)." },
                    "save_next_to_original": { "type": "boolean", "description": "Optional override to save next to the source file." },
                    "subfolder": { "type": "string", "description": "Optional subfolder name when saving next to original." },
                    "preset": { "type": "string", "description": "Preset name, e.g. H264, H265, Av1, Av2, ProRes, DnxHr, AudioOnly, WaveformVideo, ImageSequence, Dcp, Imf, StreamCopy." },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string", "description": "Optional aspect ratio: 16:9, 9:16, 4:5, 1:1, 4:3, 2.39:1." },
                    "loudness_target": { "type": "string", "description": "Optional loudness preset: ebu_r128, atsc_a85, streaming, podcast." },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer", "description": "Optional clockwise rotation: 0, 90, 180, or 270." },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number", "description": "Optional playback speed multiplier (0.25..=4.0)." },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number", "description": "Optional video fade-in duration in seconds." },
                    "video_fade_out": { "type": "number", "description": "Optional video fade-out duration in seconds." },
                    "audio_fade_in": { "type": "number", "description": "Optional audio fade-in duration in seconds." },
                    "audio_fade_out": { "type": "number", "description": "Optional audio fade-out duration in seconds." },
                    "audio_gain_db": { "type": "number", "description": "Optional audio gain in dB." },
                    "audio_offset_ms": { "type": "integer", "description": "Optional audio sync offset in milliseconds (-30000..=30000)." },
                    "replacement_audio_path": { "type": "string", "description": "Optional external audio file path to replace, mix, or add as a track." },
                    "replacement_audio_mode": { "type": "string", "description": "replace, mix, or add_track" },
                    "hdr_tonemap": { "type": "string", "description": "HDR to SDR tonemapping: off, hable, mobius, reinhard, or bt2390." },
                    "lut_path": { "type": "string", "description": "Optional 3D LUT (.cube/.3dl) file path." },
                    "brightness": { "type": "number", "description": "Optional color EQ brightness (-1.0..=1.0)." },
                    "contrast": { "type": "number", "description": "Optional color EQ contrast (0.0..=2.0, default 1.0)." },
                    "saturation": { "type": "number", "description": "Optional color EQ saturation (0.0..=3.0, default 1.0)." },
                    "gamma": { "type": "number", "description": "Optional color EQ gamma (0.1..=10.0, default 1.0)." },
                    "target_fps": { "type": "string", "description": "Optional output frame rate override (e.g. 23.976, 24, 25, 29.97, 30, 50, 59.94, 60)." },
                    "container": { "type": "string", "description": "Optional container override: mp4, mov, mkv, webm (VP9), or mxf (DNxHR)." },
                    "quality": { "type": "string", "description": "Optional quality override: high, good, balanced, or compact." },
                    "hardware_accel": { "type": "string", "description": "Optional hardware acceleration override: software, nvenc, vaapi, videotoolbox." },
                    "prores_profile": { "type": "string", "description": "Optional ProRes profile override: proxy, lt, 422, hq, 4444, 4444xq." },
                    "av2_qp": { "type": "integer", "description": "Optional AV2 constant quality QP (0..=255)." },
                    "av2_speed": { "type": "integer", "description": "Optional AV2 encoding speed preset (0..=9)." },
                    "av2_container": { "type": "string", "description": "Optional AV2 container: mkv or ivf." },
                    "dcp_resolution": { "type": "string", "description": "Optional DCP resolution: 2k_flat, 2k_scope, 4k_flat, 4k_scope." },
                    "dcp_fps": { "type": "integer", "description": "Optional DCP frame rate (24..=48)." },
                    "imf_profile": { "type": "string", "description": "Optional IMF profile: app2e_j2k, prores_hq, prores_4444." },
                    "rating_label": { "type": "string", "description": "Optional DCP rating label (e.g. PG-13)." },
                    "audio_language": { "type": "string", "description": "Optional DCP/IMF audio language tag (e.g. en, nb)." },
                    "keep_intermediate_files": { "type": "boolean", "description": "Optional flag to preserve intermediate MXF/J2K files for DCP/IMF." },
                    "waveform_style": { "type": "string", "description": "Optional waveform style (e.g. capsules, bars, wire, halo, orb, ridgeline, led_meter, cline, line)." },
                    "waveform_resolution": { "type": "string", "description": "Optional waveform resolution: 1080p, 720p, 4k, square, vertical." },
                    "image_sequence_format": { "type": "string", "description": "Optional image sequence output format: png, jpg, tiff, exr, dpx, webp." },
                    "image_sequence_jpeg_quality": { "type": "integer", "description": "Optional JPEG quality (1..=31, lower is better) for ImageSequence." },
                    "image_sequence_padding": { "type": "integer", "description": "Optional frame number digit padding (3..=8) for ImageSequence." },
                    "audio_routing": { "type": "object", "description": "Optional AudioRoutingConfig JSON object for per-track routing, downmix, or mute_all." },
                    "subtitle_routing": { "type": "object", "description": "Optional SubtitleRoutingConfig JSON object for per-track subtitle routing." },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string", "description": "Optional SMPTE timecode override (HH:MM:SS:FF)." },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string", "description": "mux or burn" },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "analyze_loudness",
            "description": "Measure EBU R128 Integrated LUFS, True Peak (dBTP), Loudness Range (LRA), and target compliance.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "target": { "type": "string", "description": "ebu_r128, atsc_a85, streaming, or podcast" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "detect_silence",
            "description": "Detect silent intervals in a media file and suggest a non-silent trim range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "noise_db": { "type": "number", "description": "Noise threshold in dB (default -40.0)." },
                    "min_duration": { "type": "number", "description": "Minimum silence duration in seconds (default 0.5)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "measure_video_quality",
            "description": "Compute PSNR, XPSNR, SSIM, optional VMAF, and optional sampled SSIMULACRA2 between a reference video and an encoded video.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reference_path": { "type": "string" },
                    "distorted_path": { "type": "string" },
                    "include_psnr": { "type": "boolean", "description": "Measure PSNR (default true)." },
                    "include_xpsnr": { "type": "boolean", "description": "Measure XPSNR when supported by FFmpeg (default true)." },
                    "include_ssim": { "type": "boolean", "description": "Measure SSIM (default true)." },
                    "include_vmaf": { "type": "boolean", "description": "Measure VMAF when libvmaf is available (default false)." },
                    "include_ssimulacra2": { "type": "boolean", "description": "Sample per-frame SSIMULACRA2 via ssimulacra2_rs (default false)." },
                    "ssimulacra2_max_frames": { "type": "integer", "description": "Maximum frames to sample for SSIMULACRA2 (default 30, range 1..=120)." }
                },
                "required": ["reference_path", "distorted_path"]
            }
        },
        {
            "name": "merge_clips",
            "description": "Concatenate or stitch 2+ clips using fast stream copy (with optional BMX MXF rewrap) or normalized re-encoding with optional crossfades and per-clip trims.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": {
                        "type": "array",
                        "items": {
                            "oneOf": [
                                { "type": "string" },
                                {
                                    "type": "object",
                                    "properties": {
                                        "path": { "type": "string" },
                                        "trim_start": { "type": "number" },
                                        "trim_end": { "type": "number" }
                                    },
                                    "required": ["path"]
                                }
                            ]
                        },
                        "description": "Array of file path strings OR objects { path, trim_start?, trim_end? }."
                    },
                    "output_path": { "type": "string" },
                    "mode": { "type": "string", "description": "reencode or stream_copy" },
                    "transition": { "type": "string", "description": "cut, crossfade_05s, crossfade_10s, or crossfade_15s" },
                    "resolution": { "type": "string", "description": "match_first, 4k, 1080p, 720p, or vertical_1080p" },
                    "fps": { "type": "integer" },
                    "preset": { "type": "string" }
                },
                "required": ["inputs", "output_path"]
            }
        },
        {
            "name": "download_url",
            "description": "Download a video or audio stream from a URL using smart-routed yt-dlp-rs / yt-dlp with optional clip section (--download-sections) and --live-from-start.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "quality": { "type": "string", "description": "best, 1080p, 720p, mp3, m4a, or opus" },
                    "section_start": { "type": "string", "description": "Optional clip start timestamp (SS, MM:SS, or HH:MM:SS)" },
                    "section_end": { "type": "string", "description": "Optional clip end timestamp (SS, MM:SS, or HH:MM:SS)" },
                    "live_from_start": { "type": "boolean", "description": "Record live streams from the beginning (--live-from-start)" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "transcribe_media",
            "description": "Transcribe speech from a media file using local Whisper (built-in FFmpeg af_whisper + Silero VAD or Whisper CLI) with optional multi-track audio selection and wav2vec2 CTC word-level forced alignment.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "model": { "type": "string", "description": "tiny, base, small, medium, large-v3, or large-v3-turbo" },
                    "model_path": { "type": "string" },
                    "language": { "type": "string" },
                    "format": { "type": "string", "description": "srt, vtt, or txt" },
                    "translate_to_english": { "type": "boolean" },
                    "audio_stream_index": { "type": "integer", "description": "Optional 0-based audio track index (0:a:<n>) for multi-track media" },
                    "vad_enabled": { "type": "boolean", "description": "Enable bundled Silero VAD speech gating (default true)." },
                    "vad_threshold": { "type": "number", "description": "Silero VAD probability threshold 0.05-0.95 (default 0.5)." },
                    "wav2vec2_align": { "type": "boolean", "description": "Run pure-Rust Candle wav2vec2 CTC forced alignment for word-level timestamps." },
                    "wav2vec2_model_dir": { "type": "string", "description": "Path to HuggingFace wav2vec2/MMS folder (config.json, vocab.json, *.safetensors)." }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "align_transcript",
            "description": "Perform pure-Rust Candle wav2vec2 CTC forced alignment on an SRT file against a media file to produce millisecond-accurate word timestamps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Absolute path to the audio/video file." },
                    "srt_path": { "type": "string", "description": "Absolute path to an existing SRT transcript to align." },
                    "model_dir": { "type": "string", "description": "HuggingFace wav2vec2/MMS safetensors directory." },
                    "audio_stream_index": { "type": "integer", "description": "Optional 0-based audio track index (0:a:<n>) for multi-track media." },
                    "write_srt": { "type": "boolean", "description": "Overwrite srt_path with refined segment timings (default false)." }
                },
                "required": ["input_path", "srt_path"]
            }
        },
        {
            "name": "upload_rclone",
            "description": "Upload a local file to a configured rclone remote or named upload profile.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "local_path": { "type": "string" },
                    "profile_name": { "type": "string", "description": "Named upload profile from Settings -> Upload (alternative to remote_name)." },
                    "remote_name": { "type": "string" },
                    "remote_path": { "type": "string" },
                    "bandwidth_limit": { "type": "string" },
                    "verify_checksum": { "type": "boolean" },
                    "upload_sidecars": { "type": "boolean" }
                },
                "required": ["local_path"]
            }
        },
        {
            "name": "analyze_bitrate",
            "description": "Analyze packet-level video bitrate distribution (average, min, peak 1s window) and GOP/keyframe cadence via ffprobe.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "bucket_secs": { "type": "number", "description": "Time bucket size in seconds (default 1.0)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "analyze_audio_peaks",
            "description": "Measure windowed audio peak and RMS levels (dBFS) and count potentially clipped windows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "clip_threshold_dbfs": { "type": "number", "description": "Peak threshold for clipping warnings (default -0.5)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "analyze_audio_phase",
            "description": "Measure stereo phase correlation (-1.0..+1.0) and detect out-of-phase intervals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "warn_threshold": { "type": "number", "description": "Phase threshold for warnings (default 0.0)." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "detect_video_events",
            "description": "Detect black frames, freeze frames, and scene cuts in a single FFmpeg pass.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "black_min_duration": { "type": "number" },
                    "freeze_min_duration": { "type": "number" },
                    "scene_threshold": { "type": "number" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "validate_dcp",
            "description": "Validate a SMPTE or Interop DCP directory (VOLINDEX, ASSETMAP, PKL, CPL, sizes, and optional SHA-1 digest verification).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string" },
                    "verify_hashes": { "type": "boolean", "description": "Verify SHA-1 digests of all PKL assets (default true)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "inspect_imf",
            "description": "Parse an IMF package directory (ASSETMAP + CPL XML) and list resolved MXF essence tracks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string" }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "ocr_bitmap_subtitles",
            "description": "Convert Blu-ray PGS (.sup), DVD VOBSUB (.idx + .sub), or embedded MKV/M2TS bitmap subtitle tracks to SRT using Tesseract OCR.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Path to .sup, .idx, or media container (.mkv/.m2ts/.ts)" },
                    "output_srt": { "type": "string", "description": "Optional output .srt path (defaults beside input)" },
                    "language": { "type": "string", "description": "Tesseract language code (default 'eng')" },
                    "track_index": { "type": "integer", "description": "Optional relative subtitle track index (0:s:N) for embedded tracks" },
                    "trim_start": { "type": "number", "description": "Optional start time offset in seconds to filter/shift OCR cues" },
                    "trim_end": { "type": "number", "description": "Optional end time in seconds to filter OCR cues" },
                    "list_tracks_only": { "type": "boolean", "description": "Only list detected PGS/VOBSUB tracks without running OCR" }
                },
                "required": ["input"]
            }
        },
        {
            "name": "capture_screenshot",
            "description": "Capture a full-resolution still frame from a media file at a given timestamp in PNG, JPEG, JPEG XL, AVIF, or TIFF.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string" },
                    "timestamp_secs": { "type": "number", "description": "Timestamp in seconds (default 0.0)" },
                    "output_dir": { "type": "string", "description": "Output directory (defaults to app output_dir)" },
                    "format": { "type": "string", "description": "png | jpg | jxl | avif | tiff" }
                },
                "required": ["input"]
            }
        },
        {
            "name": "list_keyframes",
            "description": "Fast packet-level keyframe (I-frame) timestamp scan via ffprobe, with optional lossless trim-range snapping for Stream Copy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Absolute path to video file." },
                    "trim_start": { "type": "number", "description": "Optional requested trim start (seconds) to snap to preceding keyframe." },
                    "trim_end": { "type": "number", "description": "Optional requested trim end (seconds) to snap to following keyframe." }
                },
                "required": ["input"]
            }
        },
        {
            "name": "inspect_url",
            "description": "Inspect a web video, live/upcoming premiere, or playlist URL via yt-dlp without downloading media bytes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP(S) video or playlist URL." }
                },
                "required": ["url"]
            }
        },
        {
            "name": "inspect_mxf_essence",
            "description": "Pure-Rust SMPTE ST 377-1 MXF essence header, JPEG 2000 codestream, MCA audio label, encryption, and DCI peak frame bitrate inspector.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": { "type": "string", "description": "Absolute path to an MXF essence file." }
                },
                "required": ["input"]
            }
        },
        {
            "name": "analyze_merge_conformance",
            "description": "Probes 2 or more media clips and returns Stream Copy compatibility plus per-clip conformance mismatches relative to a reference clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Ordered list of media file paths to compare."
                    },
                    "reference_index": {
                        "type": "integer",
                        "description": "Zero-based index of the reference clip (default 0)."
                    }
                },
                "required": ["inputs"]
            }
        },
        {
            "name": "cleanup_preview_cache",
            "description": "Measures or cleans the managed preview/thumbnail cache according to a PreviewCacheCleanupPolicy ('measure', 'purge', 'keep_1_day', 'keep_3_days', 'keep_7_days').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "description": "One of 'measure' (default), 'purge', 'keep_1_day', 'keep_3_days', 'keep_7_days'."
                    }
                }
            }
        },
        {
            "name": "inspect_ivf",
            "description": "Pure-Rust IVF bitstream header & frame index inspector (supports AV2 'AV02' / AV1 / VP9 IVF files).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path to .ivf file" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "render_waveform_video",
            "description": "Renders an audio clip into an animated video using AMC's native pure-Rust frequency-band visualizer ('capsules', 'bars', 'wire', 'halo', 'orb', 'ridgeline', 'led_meter').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string", "description": "Input audio or video file" },
                    "output_path": { "type": "string", "description": "Destination MP4 or transparent MOV path" },
                    "style": { "type": "string", "description": "capsules | bars | wire | halo | orb | ridgeline | led_meter" },
                    "color": { "type": "string", "description": "cyan | amber | emerald | magenta | violet | coral | white" },
                    "gradient_color": { "type": "string", "description": "Optional secondary gradient color" },
                    "width": { "type": "integer", "description": "Frame width (default 1280)" },
                    "height": { "type": "integer", "description": "Frame height (default 720)" },
                    "fps": { "type": "integer", "description": "Frame rate (default 30)" },
                    "transparent": { "type": "boolean", "description": "Emit transparent ProRes 4444 alpha MOV" }
                },
                "required": ["input_path", "output_path"]
            }
        },
        {
            "name": "diagnose_tools",
            "description": "Runs read-only architecture, compatibility, and version diagnostics across all configured media tools (ffmpeg, ffprobe, bmxtools, yt-dlp, yt-dlp-rs, avmenc, avmdec, tesseract, rclone) and local AI models (Silero VAD, Whisper, wav2vec2).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "route_download_url",
            "description": "Determines whether a URL routes to native yt-dlp-rs or upstream yt-dlp (site matching, version rules, operation constraints) and returns the routing decision.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "HTTP(S) media URL" },
                    "operation": { "type": "string", "description": "metadata | playlist | post | upcoming | download (default: metadata)" },
                    "audio_only": { "type": "boolean", "description": "When operation=download, whether audio-only extraction is requested" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "format_subtitle_cues",
            "description": "Re-formats an SRT subtitle text or file into broadcast-grade SRT or WebVTT cues with script-scaled CJK/Latin line lengths, reading-speed timing, balanced 2-line wrapping, and optional speaker attribution ('off', 'dashes', 'names') from JSON or RTTM diarization.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "srt_text": { "type": "string", "description": "Inline SRT subtitle text (provide either srt_text or srt_path)" },
                    "srt_path": { "type": "string", "description": "Path to input .srt file" },
                    "diarization_text": { "type": "string", "description": "Optional inline JSON or NIST RTTM speaker diarization segments" },
                    "diarization_path": { "type": "string", "description": "Optional path to JSON or NIST RTTM speaker diarization file" },
                    "language": { "type": "string", "description": "Optional ISO language code (e.g. en, ja, zh, ko)" },
                    "max_line_length": { "type": "integer", "description": "Max Latin characters per line (default 42; auto-scaled for CJK)" },
                    "speaker_style": { "type": "string", "description": "off | dashes | names (default: off)" },
                    "format": { "type": "string", "description": "srt | vtt (default: srt)" }
                }
            }
        },
        {
            "name": "plan_conversion",
            "description": "Dry-run planner for a media conversion: resolves output destination (including save_next_to_original/subfolder), probes source metadata, runs preflight checks, and returns the exact FFmpeg command without writing files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "save_next_to_original": { "type": "boolean", "description": "Save next to source file (overrides settings.output_destination)" },
                    "subfolder": { "type": "string", "description": "Optional subfolder name when save_next_to_original is true" },
                    "preset": { "type": "string" },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string" },
                    "loudness_target": { "type": "string" },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer" },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number" },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number" },
                    "video_fade_out": { "type": "number" },
                    "audio_fade_in": { "type": "number" },
                    "audio_fade_out": { "type": "number" },
                    "audio_gain_db": { "type": "number" },
                    "audio_offset_ms": { "type": "integer" },
                    "replacement_audio_path": { "type": "string" },
                    "replacement_audio_mode": { "type": "string" },
                    "hdr_tonemap": { "type": "string" },
                    "lut_path": { "type": "string" },
                    "brightness": { "type": "number" },
                    "contrast": { "type": "number" },
                    "saturation": { "type": "number" },
                    "gamma": { "type": "number" },
                    "target_fps": { "type": "string" },
                    "container": { "type": "string" },
                    "quality": { "type": "string" },
                    "hardware_accel": { "type": "string" },
                    "prores_profile": { "type": "string" },
                    "av2_qp": { "type": "integer" },
                    "av2_speed": { "type": "integer" },
                    "av2_container": { "type": "string" },
                    "dcp_resolution": { "type": "string" },
                    "dcp_fps": { "type": "integer" },
                    "imf_profile": { "type": "string" },
                    "rating_label": { "type": "string" },
                    "audio_language": { "type": "string" },
                    "keep_intermediate_files": { "type": "boolean" },
                    "waveform_style": { "type": "string" },
                    "waveform_resolution": { "type": "string" },
                    "image_sequence_format": { "type": "string" },
                    "image_sequence_jpeg_quality": { "type": "integer" },
                    "image_sequence_padding": { "type": "integer" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string" },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string", "description": "mux or burn" },
                    "audio_routing": { "type": "object", "description": "Optional AudioRoutingConfig JSON object." },
                    "subtitle_routing": { "type": "object", "description": "Optional SubtitleRoutingConfig JSON object." },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "submit_conversion",
            "description": "Starts an asynchronous background conversion job and returns a job_id immediately. Poll with get_job or list_jobs, and cancel with cancel_job.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "save_next_to_original": { "type": "boolean" },
                    "subfolder": { "type": "string" },
                    "preset": { "type": "string" },
                    "trim_start": { "type": "number" },
                    "trim_end": { "type": "number" },
                    "crop_aspect": { "type": "string" },
                    "loudness_target": { "type": "string" },
                    "two_pass_loudness": { "type": "boolean" },
                    "rotation": { "type": "integer" },
                    "flip_horizontal": { "type": "boolean" },
                    "flip_vertical": { "type": "boolean" },
                    "speed": { "type": "number" },
                    "deinterlace": { "type": "boolean" },
                    "video_fade_in": { "type": "number" },
                    "video_fade_out": { "type": "number" },
                    "audio_fade_in": { "type": "number" },
                    "audio_fade_out": { "type": "number" },
                    "audio_gain_db": { "type": "number" },
                    "audio_offset_ms": { "type": "integer" },
                    "replacement_audio_path": { "type": "string" },
                    "replacement_audio_mode": { "type": "string" },
                    "hdr_tonemap": { "type": "string" },
                    "lut_path": { "type": "string" },
                    "brightness": { "type": "number" },
                    "contrast": { "type": "number" },
                    "saturation": { "type": "number" },
                    "gamma": { "type": "number" },
                    "target_fps": { "type": "string" },
                    "container": { "type": "string" },
                    "quality": { "type": "string" },
                    "hardware_accel": { "type": "string" },
                    "prores_profile": { "type": "string" },
                    "av2_qp": { "type": "integer" },
                    "av2_speed": { "type": "integer" },
                    "av2_container": { "type": "string" },
                    "dcp_resolution": { "type": "string" },
                    "dcp_fps": { "type": "integer" },
                    "imf_profile": { "type": "string" },
                    "rating_label": { "type": "string" },
                    "audio_language": { "type": "string" },
                    "keep_intermediate_files": { "type": "boolean" },
                    "waveform_style": { "type": "string" },
                    "waveform_resolution": { "type": "string" },
                    "image_sequence_format": { "type": "string" },
                    "image_sequence_jpeg_quality": { "type": "integer" },
                    "image_sequence_padding": { "type": "integer" },
                    "audio_routing": { "type": "object" },
                    "subtitle_routing": { "type": "object" },
                    "title": { "type": "string" },
                    "artist": { "type": "string" },
                    "comment": { "type": "string" },
                    "timecode": { "type": "string" },
                    "subtitle_path": { "type": "string" },
                    "subtitle_mode": { "type": "string" },
                    "keep_subtitles": { "type": "boolean" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "get_job",
            "description": "Reads the live status, progress fraction, speed, ETA, output path, and any error for an asynchronous conversion job started by submit_conversion.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "list_jobs",
            "description": "Lists all asynchronous conversion jobs created in this MCP session, newest first.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "cancel_job",
            "description": "Cancels a running asynchronous conversion job by job_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "wait_for_job",
            "description": "Waits up to timeout_secs (default 30, max 300) for an asynchronous conversion job to reach a terminal state (done, failed, cancelled) or transition away from `known_state`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "description": "UUID returned by submit_conversion" },
                    "timeout_secs": { "type": "number", "description": "Maximum seconds to wait before returning current progress (default 30, range 0.1..=300)." },
                    "known_state": { "type": "string", "description": "Optional current state string (e.g. 'queued', 'running'); returns early as soon as the job transitions away from this state." }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "embed_subtitles",
            "description": "Atomically embeds one or more external .srt subtitle tracks into an MP4, MOV, MKV, or WebM video without re-encoding video or audio.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "video_path": { "type": "string", "description": "Path to the target video file (.mp4, .m4v, .mov, .mkv, .webm)." },
                    "srt_path": { "type": "string", "description": "Path to a single external .srt subtitle file (optional if `tracks` is provided)." },
                    "language": { "type": "string", "description": "Optional ISO 639-2 language code (e.g. 'eng', 'nor')." },
                    "title": { "type": "string", "description": "Optional subtitle track title." },
                    "is_default": { "type": "boolean", "description": "Mark the single embedded subtitle track as default." },
                    "is_forced": { "type": "boolean", "description": "Mark the single embedded subtitle track as forced." },
                    "tracks": {
                        "type": "array",
                        "description": "Optional array of subtitle track objects ({ srt_path, language?, title?, is_default?, is_forced? }) for multi-track embedding.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "srt_path": { "type": "string" },
                                "language": { "type": "string" },
                                "title": { "type": "string" },
                                "is_default": { "type": "boolean" },
                                "is_forced": { "type": "boolean" }
                            },
                            "required": ["srt_path"]
                        }
                    }
                },
                "required": ["video_path"]
            }
        },
        {
            "name": "conformance_merge_clips",
            "description": "Selectively re-encodes only clips that mismatch the reference clip's codec/resolution/fps/audio, then merges all clips losslessly via stream copy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "Ordered list of 2+ clip paths." },
                    "output_path": { "type": "string", "description": "Target merged output file path." },
                    "reference_index": { "type": "integer", "description": "0-based index of the reference clip whose specs mismatched clips conform to (default 0)." },
                    "preset": { "type": "string", "description": "Optional fallback preset when conforming mismatched clips." }
                },
                "required": ["inputs", "output_path"]
            }
        },
        {
            "name": "scan_camera_card",
            "description": "Scans a camera memory card directory (Sony XAVC, Panasonic P2, Canon XF/CRM, RED R3D, Blackmagic BRAW, ARRI, DCIM) and proposes grouped shots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Root path of the camera card or clip folder." },
                    "grouping_mode": { "type": "string", "description": "Optional grouping mode: single, by_day, or by_day_and_gaps (default by_day)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "compare_media_metadata",
            "description": "Probes two media files and returns structured field-by-field metadata differences (codec, resolution, HDR, timecode, audio, bitrate, C2PA).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path_a": { "type": "string", "description": "First media file path (e.g. source)." },
                    "path_b": { "type": "string", "description": "Second media file path (e.g. encoded output)." },
                    "diffs_only": { "type": "boolean", "description": "Return only differing rows (default false)." }
                },
                "required": ["path_a", "path_b"]
            }
        },
        {
            "name": "export_markers",
            "description": "Formats timeline markers into DaVinci Resolve EDL, CSV, FCPXML, or FFmpeg FFMETADATA chapters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Sequence or clip title." },
                    "fps": { "type": "number", "description": "Timeline frame rate (default 25.0)." },
                    "format": { "type": "string", "description": "edl, csv, fcpxml, or ffmetadata (default edl)." },
                    "markers": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "time_secs": { "type": "number" },
                                "label": { "type": "string" },
                                "note": { "type": "string" },
                                "color": { "type": "string" }
                            },
                            "required": ["time_secs"]
                        },
                        "description": "Array of { time_secs, label, note?, color? } objects."
                    },
                    "output_path": { "type": "string", "description": "Optional file path to write the formatted export." }
                },
                "required": ["title", "markers"]
            }
        },
        {
            "name": "get_settings",
            "description": "Returns the active Aagedal Media Converter AppSettings snapshot (output folder, presets, filename template, watch folder, post-conversion flags).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_encode_history",
            "description": "Returns persisted encode history statistics and recent conversion entries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Maximum number of recent entries to return (default 25, max 500)." }
                }
            }
        },
        {
            "name": "cleanup_old_outputs",
            "description": "Safely cleans up old AMC-owned completed outputs in an output folder using CompletedOutputLedger ownership checks. Defaults to dry_run=true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_dir": { "type": "string", "description": "Folder to scan (defaults to configured output_dir)." },
                    "max_age_days": { "type": "integer", "description": "Delete AMC-owned outputs older than N days (defaults to settings.output_cleanup_days)." },
                    "dry_run": { "type": "boolean", "description": "If true (default), reports what would be removed without deleting any files." }
                }
            }
        },
        {
            "name": "validate_imf",
            "description": "Validates a SMPTE ST 2067-3 IMF package directory (ASSETMAP, PKL SHA-1 hashes, EssenceDescriptorList, SourceEncoding linkage, and MXF essence headers).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Path to IMF package directory." },
                    "verify_hashes": { "type": "boolean", "description": "Verify PKL SHA-1 file digests (default true)." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "get_app_status",
            "description": "Returns MCP access status (mcp_enabled, approved source folders, output folder, active job counts, and binary availability).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_media",
            "description": "List supported media files inside an approved source folder (or across all approved folders if `folder` is omitted) with optional filename/extension filtering and pagination.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Optional directory to scan (defaults to approved source folders or output_dir)." },
                    "recursive": { "type": "boolean", "description": "Scan subdirectories recursively (default false)." },
                    "name_contains": { "type": "string", "description": "Optional case-insensitive substring filter on file names." },
                    "extensions": { "type": "array", "items": { "type": "string" }, "description": "Optional list of file extensions to include (e.g. ['mov', 'mxf'])." },
                    "limit": { "type": "integer", "description": "Maximum number of files to return (default 50, max 200)." },
                    "offset": { "type": "integer", "description": "Number of sorted entries to skip for pagination (default 0)." }
                }
            }
        },
        {
            "name": "inspect_media",
            "description": "Alias for `probe_media` matching SwiftUI MCP naming: probes video/audio/subtitle streams, container metadata, duration, timecode, and C2PA status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to media file." }
                },
                "required": ["path"]
            }
        }
    ])
}
