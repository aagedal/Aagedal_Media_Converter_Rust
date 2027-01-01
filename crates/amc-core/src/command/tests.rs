use super::*;
use crate::audio_routing::{AudioChannelOperation, AudioTrackEncoding};
use crate::filename::FileNameProcessingSettings;
use crate::preset::{AnimatedStillFormat, CodecAudioFormat, CodecContainer, TvFramerateMode};
use crate::preset::{CodecQualityLevel, CodecResolutionLimit, WebCodecSettings};

/// Default options with `edit` applied to the shared fields and to the H.264, H.265 and
/// AV1 settings.
fn web_codec_opts(edit: impl Fn(&mut WebCodecSettings)) -> PresetOptions {
    let mut opts = PresetOptions::default();
    opts.edit_all_web_codecs(edit);
    opts
}

#[test]
fn builds_h264_command_with_trim() {
    let opts = PresetOptions::default();
    let trim = TrimPlan {
        start: Some(2.5),
        end: Some(10.0),
    };
    let cmd = FfmpegCommandBuilder::build(
        Path::new("/tmp/clip.mov"),
        Path::new("/tmp/clip_h264.mp4"),
        ExportPreset::H264,
        &opts,
        &trim,
        Some(30.0),
    )
    .unwrap();

    assert!(cmd.args.contains(&"-ss".to_string()));
    assert!(cmd.args.contains(&"2.500".to_string()));
    assert!(cmd.args.contains(&"-t".to_string()));
    assert!(cmd.args.contains(&"7.500".to_string()));
    assert!(cmd.args.contains(&"libx264".to_string()));
    assert_eq!(cmd.effective_duration, Some(7.5));
}

#[test]
fn rejects_inverted_trim_range() {
    let opts = PresetOptions::default();
    let trim = TrimPlan {
        start: Some(12.0),
        end: Some(5.0),
    };
    let err = FfmpegCommandBuilder::build(
        Path::new("/tmp/clip.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &opts,
        &trim,
        Some(30.0),
    )
    .unwrap_err();
    assert!(matches!(err, CommandBuildError::InvalidTrimRange { .. }));
}

#[test]
fn stream_copy_keeps_source_extension() {
    let opts = PresetOptions::default();
    let out = resolve_output_path(
        Path::new("/nonexistent/test.mkv"),
        Path::new("/nonexistent"),
        ExportPreset::StreamCopy,
        &opts,
        None,
        true,
    );
    assert_eq!(out, PathBuf::from("/nonexistent/test_copy.mkv"));
}

#[test]
fn injects_loudnorm_and_promotes_audio_copy() {
    let opts = web_codec_opts(|c| c.audio_format = CodecAudioFormat::Copy);
    let loud = LoudnessConfig::for_target(crate::loudness::LoudnessTarget::EbuR128);
    let cmd = FfmpegCommandBuilder::build_with_loudness(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &opts,
        &TrimPlan::default(),
        None,
        None,
        Some(&loud),
        None,
        None,
        Some(10.0),
    )
    .unwrap();

    let af_idx = cmd.args.iter().position(|a| a == "-af").unwrap();
    assert!(cmd.args[af_idx + 1].contains("loudnorm=I=-23.0"));
    let ca_idx = cmd.args.iter().position(|a| a == "-c:a").unwrap();
    assert_eq!(cmd.args[ca_idx + 1], "aac");
}

#[test]
fn custom_preset_audio_copy_promotes_at_a_fixed_bitrate() {
    // Custom presets have no audio bitrate setting, so the shared (VP9 pane) value is ignored.
    let mut opts = PresetOptions {
        audio_bitrate: crate::preset::AudioBitrate::K128,
        ..Default::default()
    };
    opts.custom_slots[0].ffmpeg_args = "-c:v libx264 -c:a copy".into();
    let loud = LoudnessConfig::for_target(crate::loudness::LoudnessTarget::EbuR128);
    let cmd = FfmpegCommandBuilder::build_with_loudness(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::Custom1,
        &opts,
        &TrimPlan::default(),
        None,
        None,
        Some(&loud),
        None,
        None,
        Some(10.0),
    )
    .unwrap();
    assert!(cmd.args.windows(2).any(|w| w == ["-c:a", "aac"]), "{:?}", cmd.args);
    assert!(cmd.args.windows(2).any(|w| w == ["-b:a", "256k"]), "{:?}", cmd.args);
}

#[test]
fn vaapi_command_initializes_device_and_hwupload_after_subtitles() {
    let opts = web_codec_opts(|c| c.hardware_accel = HardwareAccel::Vaapi);
    let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/sub.srt"));
    sub.mode = SubtitleMode::BurnIn;
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            subtitle: Some(&sub),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();

    if HardwareAccel::Vaapi.effective_for_current_platform() == HardwareAccel::Vaapi {
        let dev_idx = cmd.args.iter().position(|a| a == "-vaapi_device").unwrap();
        let in_idx = cmd.args.iter().position(|a| a == "-i").unwrap();
        assert!(dev_idx < in_idx);
        let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
        let vf = &cmd.args[vf_idx + 1];
        let sub_pos = vf.find("subtitles=").unwrap();
        let upload_pos = vf.find("format=nv12,hwupload").unwrap();
        assert!(sub_pos < upload_pos);
    } else {
        // On macOS, VA-API falls back cleanly to Software without injecting -vaapi_device
        assert!(!cmd.args.iter().any(|a| a == "-vaapi_device"));
    }
}

#[test]
fn resolve_output_never_overwrites_source_and_numbers_existing_dcp_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("clip.mp4");
    std::fs::write(&src, b"data").unwrap();

    let opts = PresetOptions::default();
    // Even with overwrite=true and template="{name}", must not return `src` itself
    let out = resolve_output_path_with_template(
        &src,
        dir.path(),
        ExportPreset::H264,
        &opts,
        "{name}",
        None,
        true,
    );
    assert_ne!(out, src);

    // Existing DCP directory collides when overwrite=false
    std::fs::create_dir_all(dir.path().join("clip_DCP")).unwrap();
    let dcp_out = resolve_output_path_with_template(
        &src,
        dir.path(),
        ExportPreset::Dcp,
        &opts,
        "{name}{suffix}",
        None,
        false,
    );
    assert_eq!(dcp_out.with_extension(""), dir.path().join("clip_DCP_1"));
}

#[test]
fn stream_copy_applies_clean_bframe_end_cut_and_eof() {
    let opts = PresetOptions::default();
    let trim = TrimPlan {
        start: Some(2.0),
        end: Some(12.0),
    };
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::StreamCopy,
        &opts,
        &trim,
        &CommandExtras {
            stream_copy_end_cut: Some(StreamCopyEndCut::At {
                end: 10.08,
                frame: 0.04,
            }),
            ..Default::default()
        },
        None,
        Some(30.0),
    )
    .unwrap();
    let t_idx = cmd.args.iter().position(|a| a == "-t").unwrap();
    assert_eq!(cmd.args[t_idx + 1], "10.080000");
    let bsf_idx = cmd.args.iter().position(|a| a == "-bsf:v").unwrap();
    assert!(cmd.args[bsf_idx + 1].starts_with("noise=drop="));

    let cmd_eof = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::StreamCopy,
        &opts,
        &trim,
        &CommandExtras {
            stream_copy_end_cut: Some(StreamCopyEndCut::EndOfFile),
            ..Default::default()
        },
        None,
        Some(30.0),
    )
    .unwrap();
    assert!(!cmd_eof.args.contains(&"-t".to_string()));
    assert!(!cmd_eof.args.contains(&"-bsf:v".to_string()));
}

#[test]
fn speed_trim_places_t_before_input_and_tv_interlace_stays_after_adjustments() {
    let opts = PresetOptions {
        tv_framerate: TvFramerateMode::I50,
        ..Default::default()
    };
    let trim = TrimPlan {
        start: Some(2.0),
        end: Some(10.0),
    };
    let adj = MediaAdjustments {
        speed: 0.5,
        flip_horizontal: true,
        ..Default::default()
    };
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mxf"),
        ExportPreset::TvHevc,
        &opts,
        &trim,
        &CommandExtras {
            adjustments: Some(&adj),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(20.0),
    )
    .unwrap();

    let t_idx = cmd.args.iter().position(|a| a == "-t").unwrap();
    let in_idx = cmd.args.iter().position(|a| a == "-i").unwrap();
    assert!(t_idx < in_idx, "speed-adjusted trim `-t` must precede `-i`");
    assert_eq!(cmd.args[t_idx + 1], "8.000");

    let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
    let vf = &cmd.args[vf_idx + 1];
    let flip_pos = vf.find("hflip").unwrap();
    let interlace_pos = vf.find("tinterlace=interleave_top").unwrap();
    assert!(flip_pos < interlace_pos, "adjustments must run before TV re-interlacing");
}

#[test]
fn audio_routing_downmix_promotes_copy_and_stream_copy_keeps_subtitles() {
    use crate::audio_routing::{AudioTrackRoute, ChannelDownmix};

    let opts = web_codec_opts(|c| c.audio_format = CodecAudioFormat::Copy);
    let mut routing = AudioRoutingConfig {
        tracks: vec![AudioTrackRoute {
            source_audio_index: 0,
            enabled: true,
            downmix: ChannelDownmix::Stereo,
            custom_title: None,
            encoding: AudioTrackEncoding::Preset,
            mca_override: crate::audio_routing::AudioTrackMcaOverride::Auto,
            mca_audio_element: None,
        }],
        mixdown_to_stereo: false,
        mute_all: false,
        channel_operation: None,
    };
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mkv"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            ..Default::default()
        },
        None,
        Some(10.0),
    )
    .unwrap();
    let ca_idx = cmd.args.iter().position(|a| a == "-c:a").unwrap();
    assert_eq!(cmd.args[ca_idx + 1], "aac");

    routing.tracks[0].downmix = ChannelDownmix::Original;
    routing.tracks[0].custom_title = Some("Main".into());
    let sc = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mkv"),
        Path::new("/tmp/out.mkv"),
        ExportPreset::StreamCopy,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            keep_subtitles: true,
            ..Default::default()
        },
        None,
        Some(10.0),
    )
    .unwrap();
    assert!(
        sc.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s?"),
        "StreamCopy + custom audio routing + keep_subtitles must map 0:s?"
    );
}

#[test]
fn custom_stem_path_traversal_cannot_escape_output_dir() {
    let dir = tempfile::tempdir().unwrap();
    let src = Path::new("/media/input.mov");
    let opts = PresetOptions::default();
    let proc = FileNameProcessingSettings::default();
    for bad in ["../../evil", "../outside", "/etc/passwd", "..", ".", "..."] {
        let resolved = resolve_output_path_with_processing(
            src,
            dir.path(),
            ExportPreset::H264,
            &opts,
            "{name}{suffix}",
            Some(bad),
            None,
            None,
            None,
            &proc,
            true,
        );
        assert_eq!(
            resolved.parent(),
            Some(dir.path()),
            "resolved path {resolved:?} escaped output_dir for stem {bad:?}"
        );
    }
}

#[test]
fn speed_change_strips_chapters_and_subtitles_and_shifts_burnin_pts() {
    let opts = PresetOptions::default();
    let trim = TrimPlan {
        start: Some(5.0),
        end: Some(15.0),
    };
    let adj = MediaAdjustments {
        speed: 2.0,
        ..Default::default()
    };
    let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/captions.srt"));
    sub.mode = SubtitleMode::BurnIn;
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &opts,
        &trim,
        &CommandExtras {
            adjustments: Some(&adj),
            subtitle: Some(&sub),
            keep_subtitles: true,
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(30.0),
    )
    .unwrap();

    assert!(
        cmd.args.windows(2).any(|w| w[0] == "-map_chapters" && w[1] == "-1"),
        "speed change must strip stale chapters"
    );
    assert!(
        !cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s?"),
        "speed change must omit soft subtitles"
    );
    let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
    let vf = &cmd.args[vf_idx + 1];
    assert!(
        vf.contains("setpts=PTS+5.000/TB,subtitles="),
        "burn-in subtitle with trim.start must shift PTS forward, got: {vf}"
    );
    assert!(
        vf.contains(",setpts=PTS-STARTPTS,setpts=0.500000*PTS"),
        "burn-in subtitle must reset PTS before speed setpts, got: {vf}"
    );

    // AudioOnly + speed + trim must also place -t before -i
    let audio_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.wav"),
        Path::new("/tmp/out.wav"),
        ExportPreset::AudioOnly,
        &opts,
        &trim,
        &CommandExtras {
            adjustments: Some(&adj),
            ..Default::default()
        },
        None,
        Some(30.0),
    )
    .unwrap();
    let t_idx = audio_cmd.args.iter().position(|a| a == "-t").unwrap();
    let in_idx = audio_cmd.args.iter().position(|a| a == "-i").unwrap();
    assert!(t_idx < in_idx, "AudioOnly speed+trim must place -t on input");
}

#[test]
fn rotation_runs_before_cineform_pad_and_broadcast_scale_and_vp9_xdcam_options_emit() {
    use crate::{
        CineFormProfile, CineFormQuality, VideoRotation, Vp9BitDepth, Vp9Container, Vp9Speed,
        XdcamAudioChannels, XdcamFormat,
    };

    // 1. CineForm quality + profile + rotation ordering
    let cf_opts = PresetOptions {
        cineform_profile: CineFormProfile::Rgba4444,
        cineform_quality: CineFormQuality::FilmScan2,
        ..Default::default()
    };
    let rot = MediaAdjustments {
        rotation: VideoRotation::Clockwise90,
        ..Default::default()
    };
    let cf_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mov"),
        ExportPreset::CineForm,
        &cf_opts,
        &TrimPlan::default(),
        &CommandExtras {
            adjustments: Some(&rot),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    let vf_idx = cf_cmd.args.iter().position(|a| a == "-vf").unwrap();
    let vf = &cf_cmd.args[vf_idx + 1];
    assert!(
        vf.find("transpose=1").unwrap() < vf.find("pad=w=ceil").unwrap(),
        "rotation must precede CineForm mod-16 padding, got: {vf}"
    );
    assert!(cf_cmd.args.windows(2).any(|w| w[0] == "-quality" && w[1] == "film2"));
    assert!(cf_cmd.args.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "gbrap12le"));

    // 2. VP9 10-bit + speed + MKV container
    let vp9_opts = PresetOptions {
        vp9_container: Vp9Container::Mkv,
        vp9_bit_depth: Vp9BitDepth::Bit10,
        vp9_speed: Vp9Speed::Slow,
        ..Default::default()
    };
    let vp9_cmd = FfmpegCommandBuilder::build(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mkv"),
        ExportPreset::Vp9,
        &vp9_opts,
        &TrimPlan::default(),
        Some(10.0),
    )
    .unwrap();
    assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-profile:v" && w[1] == "2"));
    assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-pix_fmt" && w[1] == "yuv420p10le"));
    assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-cpu-used" && w[1] == "0"));
    assert!(vp9_cmd.args.windows(2).any(|w| w[0] == "-deadline" && w[1] == "good"));

    // 3. XDCAM HD422 Sony broadcast flags + 8-channel format
    let xd_opts = PresetOptions {
        xdcam_format: XdcamFormat::I5994_1080,
        xdcam_audio_channels: XdcamAudioChannels::Ch8,
        ..Default::default()
    };
    let xd_cmd = FfmpegCommandBuilder::build(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mxf"),
        ExportPreset::XdcamHd422,
        &xd_opts,
        &TrimPlan::default(),
        Some(10.0),
    )
    .unwrap();
    assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-rc_init_occupancy" && w[1] == "17825792"));
    assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-mpv_flags" && w[1] == "+strict_gop"));
    assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-ac" && w[1] == "8"));
    assert!(xd_cmd.args.windows(2).any(|w| w[0] == "-g" && w[1] == "15"));
}

#[test]
fn animated_webp_uses_libwebp_anim_nvenc_uses_vbr_and_pcm_mp4_coerces() {
    // 1. Animated WebP uses libwebp_anim and honors AnimatedStillOptions
    let webp_opts = PresetOptions {
        animated_still_format: AnimatedStillFormat::Webp,
        animated_still: crate::preset::AnimatedStillOptions {
            fps: 20,
            quality: 82,
            lossless: true,
            loop_count: 3,
            max_dimension: 720,
        },
        ..Default::default()
    };
    let webp_cmd = FfmpegCommandBuilder::build(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.webp"),
        ExportPreset::AnimatedStill,
        &webp_opts,
        &TrimPlan::default(),
        Some(5.0),
    )
    .unwrap();
    assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-c:v" && w[1] == "libwebp_anim"));
    assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-lossless" && w[1] == "1"));
    assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-q:v" && w[1] == "82"));
    assert!(webp_cmd.args.windows(2).any(|w| w[0] == "-loop" && w[1] == "3"));
    let vf = webp_cmd.args.windows(2).find(|w| w[0] == "-vf").unwrap()[1].as_str();
    assert!(vf.contains("fps=20,"));

    // 2. NVENC uses -rc vbr -b:v 0 alongside -cq, and PCM in MP4 coerces to AAC
    let nv_opts = web_codec_opts(|c| {
        c.hardware_accel = HardwareAccel::Nvenc;
        c.container = CodecContainer::Mp4;
        c.audio_format = CodecAudioFormat::Pcm24;
    });
    let nv_cmd = FfmpegCommandBuilder::build(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &nv_opts,
        &TrimPlan::default(),
        Some(10.0),
    )
    .unwrap();
    if HardwareAccel::Nvenc.effective_for_current_platform() == HardwareAccel::Nvenc {
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-rc" && w[1] == "vbr"));
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-b:v" && w[1] == "0"));
    } else {
        assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-c:v" && w[1] == "libx264"));
    }
    assert!(nv_cmd.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "aac"));

    // 3. Bitmap subtitle codecs are skipped when muxing MP4 mov_text
    let sub_extras = CommandExtras {
        keep_subtitles: true,
        source_subtitle_codecs: vec!["hdmv_pgs_subtitle".into(), "subrip".into()],
        ..Default::default()
    };
    let sub_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mkv"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &sub_extras,
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(sub_cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:1?"));
    assert!(!sub_cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:0?"));

    // 4. Pixel format alpha helper rejects gray/vaapi/cuda and accepts real alpha formats
    assert!(!crate::metadata::pixel_format_has_alpha("gray"));
    assert!(!crate::metadata::pixel_format_has_alpha("vaapi"));
    assert!(!crate::metadata::pixel_format_has_alpha("cuda"));
    assert!(crate::metadata::pixel_format_has_alpha("rgba"));
    assert!(crate::metadata::pixel_format_has_alpha("yuva444p10le"));
    assert!(crate::metadata::pixel_format_has_alpha("gbrap12le"));

    // 5. Cross-platform settings snapshot with VideoToolbox deserializes cleanly everywhere
    let mac_json = r#"{"preset_options":{"hardware_accel":"VideoToolbox"}}"#;
    let imported = crate::settings::AppSettings::import_snapshot(mac_json).unwrap();
    assert_eq!(imported.schema_version, crate::settings::CURRENT_SETTINGS_SCHEMA_VERSION);
    assert_eq!(
        crate::preset::parse_preset_name("hevc", &imported.preset_options),
        Some(ExportPreset::H265)
    );
}

#[test]
fn builds_channel_ops_replacement_audio_embedded_burn_and_disabled_tc() {
    // 1. Audio channel operation: MergeToStereo + SwapChannels + SplitToMono
    let mut routing = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::MergeToStereo(vec![0, 1])),
        ..Default::default()
    };
    let cmd_merge = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    let fc = cmd_merge
        .args
        .windows(2)
        .find(|w| w[0] == "-filter_complex")
        .map(|w| w[1].as_str())
        .unwrap();
    assert!(fc.contains("amerge=inputs=2"));

    routing.channel_operation = Some(AudioChannelOperation::SplitToMono {
        stream_index: 0,
        layout: "stereo".into(),
    });
    let cmd_split = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mov"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd_split.args.windows(2).any(|w| w[0] == "-map" && w[1] == "[L]"));
    assert!(cmd_split.args.windows(2).any(|w| w[0] == "-map" && w[1] == "[R]"));

    // 2. External replacement audio (Replace and Mix modes)
    let adj_replace = MediaAdjustments {
        replacement_audio_path: Some(PathBuf::from("/tmp/vo.wav")),
        replacement_audio_mode: ReplacementAudioMode::Replace,
        ..Default::default()
    };
    let cmd_rep = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            adjustments: Some(&adj_replace),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd_rep.args.windows(2).any(|w| w[0] == "-i" && w[1] == "/tmp/vo.wav"));
    assert!(cmd_rep.args.windows(2).any(|w| w[0] == "-map" && w[1] == "1:a:0"));
    assert!(cmd_rep.args.contains(&"-shortest".to_string()));

    let adj_mix = MediaAdjustments {
        replacement_audio_path: Some(PathBuf::from("/tmp/music.wav")),
        replacement_audio_mode: ReplacementAudioMode::Mix,
        ..Default::default()
    };
    let cmd_mix = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/in.mp4"),
        Path::new("/tmp/out.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            adjustments: Some(&adj_mix),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd_mix
        .args
        .iter()
        .any(|a| a.contains("[0:a:0][1:a:0]amix=inputs=2")));

    // 3. Embedded subtitle burn-in with top position & background box + disabled timecode
    let mut sub = SubtitleAttachment::from_embedded_stream(1, Some("eng"));
    sub.burn_style.background_box = true;
    sub.burn_style.position = crate::subtitles::SubtitleBurnPosition::Top;
    sub.burn_style.font_size = 30;
    let edits = MetadataEdits {
        timecode_mode: TimecodeMode::Disable,
        ..Default::default()
    };
    let cmd_sub = FfmpegCommandBuilder::build_with_extras(
        Path::new("/tmp/source.mkv"),
        Path::new("/tmp/out.mov"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            subtitle: Some(&sub),
            metadata_edits: Some(&edits),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    let vf = cmd_sub
        .args
        .windows(2)
        .find(|w| w[0] == "-vf")
        .map(|w| w[1].as_str())
        .unwrap();
    assert!(vf.contains(":si=1:"));
    assert!(vf.contains("Alignment=8"));
    assert!(vf.contains("BorderStyle=3"));
    assert!(cmd_sub.args.windows(2).any(|w| w[0] == "-write_tmcd" && w[1] == "0"));

    // 4. SpecialCharRemovalMode (Loose keeps Unicode & safe punctuation, Strict strips non-ASCII) & CommentDateFormat
    let loose = crate::filename::FileNameProcessingSettings {
        special_char_mode: crate::filename::SpecialCharRemovalMode::Loose,
        ..Default::default()
    };
    assert_eq!(loose.sanitize_source_stem("Café! #1:bad?"), "Café! #1bad");
    let strict = crate::filename::FileNameProcessingSettings {
        special_char_mode: crate::filename::SpecialCharRemovalMode::Strict,
        ..Default::default()
    };
    assert_eq!(strict.sanitize_source_stem("Café! #1"), "Caf 1");

    let cs = crate::settings::CommentSettings {
        date_format: crate::settings::CommentDateFormat::DdMmmYyyy,
        ..Default::default()
    };
    let formatted = cs.format_comment(Some("Master"), true, "2026-12-12").unwrap();
    assert!(formatted.contains("12 Dec 2026"));
}

#[test]
fn builds_wav_bit_depth_mp4_aac_and_svtav1_params() {
    // WAV 32-bit float with RF64 auto
    let opts_wav = PresetOptions {
        audio_only_format: AudioOnlyFormat::Wav,
        audio_only_wav_bit_depth: crate::preset::WavBitDepth::Float32,
        ..Default::default()
    };
    let cmd_wav = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.wav"),
        ExportPreset::AudioOnly,
        &opts_wav,
        &TrimPlan::default(),
        &CommandExtras::default(),
        None,
        None,
    )
    .unwrap();
    assert!(cmd_wav.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "pcm_f32le"));
    assert!(cmd_wav.args.windows(2).any(|w| w[0] == "-rf64" && w[1] == "auto"));

    // MP4 Audio (AAC) with faststart
    let opts_mp4a = PresetOptions {
        audio_only_format: AudioOnlyFormat::Mp4Aac,
        ..Default::default()
    };
    let cmd_mp4a = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::AudioOnly,
        &opts_mp4a,
        &TrimPlan::default(),
        &CommandExtras::default(),
        None,
        None,
    )
    .unwrap();
    assert!(cmd_mp4a.args.windows(2).any(|w| w[0] == "-c:a" && w[1] == "aac"));
    assert!(cmd_mp4a.args.windows(2).any(|w| {
        w[0] == "-movflags"
            && w[1].contains("+faststart")
            && w[1].contains("+use_metadata_tags")
    }));

    // AV1 SVT-AV1 tune, film-grain, fast-decode
    let opts_av1 = PresetOptions {
        hardware_accel: HardwareAccel::Software,
        av1_tune: crate::preset::Av1Tune::Ssim,
        av1_film_grain: 12,
        av1_fast_decode: true,
        ..Default::default()
    };
    let cmd_av1 = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mkv"),
        ExportPreset::Av1,
        &opts_av1,
        &TrimPlan::default(),
        &CommandExtras::default(),
        None,
        None,
    )
    .unwrap();
    let svt_params = cmd_av1
        .args
        .windows(2)
        .find(|w| w[0] == "-svtav1-params")
        .map(|w| w[1].as_str())
        .expect("-svtav1-params emitted");
    assert!(svt_params.contains("tune=2"));
    assert!(svt_params.contains("film-grain=12"));
    assert!(svt_params.contains("fast-decode=1"));
}

#[test]
fn broadcast_mono_split_deinterlace_untagged_color_apac_loudnorm_sr_and_trimmed_tc() {
    use crate::metadata::{AudioStream, FrameRate, VideoStream};
    use crate::preset::{AvcIntraAudioChannels, AvcIntraClass};

    let meta = MediaMetadata {
        duration: Some(30.0),
        timecode: Some("01:00:00:00".into()),
        video_streams: vec![VideoStream {
            width: Some(720),
            height: Some(576),
            pixel_format: Some("yuv420p".into()),
            frame_rate: Some(FrameRate {
                numerator: 25,
                denominator: 1,
            }),
            is_interlaced: Some(true),
            ..Default::default()
        }],
        audio_streams: vec![
            AudioStream {
                codec: Some("aac".into()),
                channels: Some(2),
                sample_rate: Some(44_100),
                ..Default::default()
            },
            AudioStream {
                codec: Some("apac".into()),
                channels: Some(4),
                sample_rate: Some(48_000),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    // 1. AVC-Intra 50 + 4-ch mono PCM split + auto-deinterlace + untagged SD->HD color plan + trimmed TC offset
    let opts_avc = PresetOptions {
        avc_intra_class: AvcIntraClass::Class50,
        avc_intra_audio_channels: AvcIntraAudioChannels::Ch4,
        ..Default::default()
    };
    let trim = TrimPlan {
        start: Some(10.0),
        end: Some(20.0),
    };
    let cmd_avc = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/sd_interlaced.mov"),
        Path::new("/out/broadcast.mxf"),
        ExportPreset::TvAvcIntra,
        &opts_avc,
        &trim,
        &CommandExtras {
            source_metadata: Some(&meta),
            ..Default::default()
        },
        Some((720, 576)),
        Some(30.0),
    )
    .unwrap();
    assert!(cmd_avc.args.iter().any(|a| a.contains("avcintra-class=50")));
    assert!(cmd_avc.args.windows(2).any(|w| w[0] == "-b:v" && w[1] == "50M"));
    let fc = cmd_avc
        .args
        .windows(2)
        .find(|w| w[0] == "-filter_complex")
        .map(|w| w[1].as_str())
        .expect("mono split filter_complex");
    assert!(fc.contains("pan=mono|c0=c0"));
    assert!(fc.contains("pan=mono|c0=c1"));
    assert!(fc.contains("volume=0"));
    assert_eq!(
        cmd_avc
            .args
            .windows(2)
            .filter(|w| w[0] == "-map" && w[1].starts_with("[mono"))
            .count(),
        4
    );
    let vf = cmd_avc
        .args
        .windows(2)
        .find(|w| w[0] == "-vf")
        .map(|w| w[1].as_str())
        .expect("-vf present");
    assert!(vf.starts_with("bwdif=mode=send_field:parity=auto:deint=all,"));
    // Untagged SD (576p) -> HD (1080p) adds bt470bg input hint before -i and bt709 output tag
    let in_idx = cmd_avc.args.iter().position(|a| a == "-i").unwrap();
    let cs_in = cmd_avc
        .args
        .windows(2)
        .position(|w| w[0] == "-colorspace" && w[1] == "bt470bg")
        .expect("SD bt470bg input hint");
    assert!(cs_in < in_idx);
    assert!(cmd_avc
        .args
        .windows(2)
        .any(|w| w[0] == "-colorspace" && w[1] == "bt709"));
    // Trimmed source timecode shifted +10s @ 25fps => 01:00:10:00
    assert!(cmd_avc
        .args
        .windows(2)
        .any(|w| w[0] == "-timecode" && w[1] == "01:00:10:00"));

    // 2. APAC filtering + loudnorm sample-rate preservation (44100 Hz)
    let opts_h264 = PresetOptions {
        loudness: LoudnessConfig::for_target(crate::loudness::LoudnessTarget::EbuR128),
        ..Default::default()
    };
    let cmd_h264 = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/spatial.mov"),
        Path::new("/out/web.mp4"),
        ExportPreset::H264,
        &opts_h264,
        &TrimPlan::default(),
        &CommandExtras {
            loudness: Some(&opts_h264.loudness),
            source_metadata: Some(&meta),
            ..Default::default()
        },
        Some((720, 576)),
        Some(30.0),
    )
    .unwrap();
    assert!(cmd_h264.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:a:0"));
    assert!(!cmd_h264.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:a:1"));
    let af = cmd_h264
        .args
        .windows(2)
        .find(|w| w[0] == "-af")
        .map(|w| w[1].as_str())
        .expect("-af loudnorm");
    assert!(af.contains("loudnorm="));
    assert!(af.contains(",aresample=44100"));

    // 3. Custom preset slot apply_crop & apply_audio_routing gating
    let mut opts_custom = PresetOptions::default();
    opts_custom.custom_slots[0].apply_crop = false;
    opts_custom.custom_slots[0].apply_audio_routing = false;
    let crop = CropRect {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        preset: None,
    };
    let routing = AudioRoutingConfig {
        mute_all: true,
        ..Default::default()
    };
    let cmd_custom_off = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::Custom1,
        &opts_custom,
        &TrimPlan::default(),
        &CommandExtras {
            crop: Some(&crop),
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(!cmd_custom_off.args.iter().any(|a| a.contains("crop=")));
    assert!(!cmd_custom_off.args.iter().any(|a| a == "-an"));

    opts_custom.custom_slots[0].apply_crop = true;
    opts_custom.custom_slots[0].apply_audio_routing = true;
    let cmd_custom_on = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::Custom1,
        &opts_custom,
        &TrimPlan::default(),
        &CommandExtras {
            crop: Some(&crop),
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd_custom_on.args.iter().any(|a| a.contains("crop=")));
    assert!(cmd_custom_on.args.iter().any(|a| a == "-an"));
}

#[test]
fn prores_4444_conditional_alpha_audio_only_amerge_and_svtav1_params() {
    use crate::metadata::{AudioStream, VideoStream};
    use crate::preset::ProResProfile;
    // 1. ProRes 4444 uses yuv444p10le for opaque source and yuva444p10le for alpha source
    let mut opts = PresetOptions {
        prores_profile: ProResProfile::FourFourFourFour,
        ..Default::default()
    };
    let mut opaque_meta = MediaMetadata::default();
    opaque_meta.video_streams.push(VideoStream {
        codec: Some("h264".into()),
        pixel_format: Some("yuv420p".into()),
        ..Default::default()
    });
    let cmd_opaque = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mp4"),
        Path::new("/out/clip.mov"),
        ExportPreset::ProRes,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&opaque_meta),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(5.0),
    )
    .unwrap();
    let pix_idx = cmd_opaque.args.iter().position(|a| a == "-pix_fmt").unwrap();
    assert_eq!(cmd_opaque.args[pix_idx + 1], "yuv444p10le");

    let mut alpha_meta = MediaMetadata::default();
    alpha_meta.video_streams.push(VideoStream {
        codec: Some("prores".into()),
        pixel_format: Some("yuva444p10le".into()),
        ..Default::default()
    });
    let cmd_alpha = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/alpha.mov"),
        Path::new("/out/alpha.mov"),
        ExportPreset::ProRes,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&alpha_meta),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(5.0),
    )
    .unwrap();
    let pix_idx_a = cmd_alpha.args.iter().position(|a| a == "-pix_fmt").unwrap();
    assert_eq!(cmd_alpha.args[pix_idx_a + 1], "yuva444p10le");

    // 2. AudioOnly WAV merges multi-stream audio via amerge
    let mut multi_audio_meta = MediaMetadata::default();
    multi_audio_meta.audio_streams.push(AudioStream {
        codec: Some("pcm_s24le".into()),
        channels: Some(1),
        ..Default::default()
    });
    multi_audio_meta.audio_streams.push(AudioStream {
        codec: Some("pcm_s24le".into()),
        channels: Some(1),
        ..Default::default()
    });
    opts.audio_only_format = AudioOnlyFormat::Wav;
    let cmd_wav = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/multi.mxf"),
        Path::new("/out/multi.wav"),
        ExportPreset::AudioOnly,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&multi_audio_meta),
            ..Default::default()
        },
        None,
        Some(5.0),
    )
    .unwrap();
    assert!(
        cmd_wav
            .args
            .iter()
            .any(|a| a.contains("amerge=inputs=2[amc_aout]"))
    );

    // 3. SVT-AV1 advanced params
    opts.av1_film_grain = 8;
    opts.av1_film_grain_denoise = true;
    opts.av1_sharpness = 2;
    opts.av1_variance_boost = 2;
    opts.av1_variance_boost_curve = 1;
    let cmd_av1 = FfmpegCommandBuilder::build(
        Path::new("/in/clip.mp4"),
        Path::new("/out/clip.mp4"),
        ExportPreset::Av1,
        &opts,
        &TrimPlan::default(),
        Some(5.0),
    )
    .unwrap();
    let svt_idx = cmd_av1
        .args
        .iter()
        .position(|a| a == "-svtav1-params")
        .unwrap();
    let svt = &cmd_av1.args[svt_idx + 1];
    assert!(svt.contains("film-grain=8"));
    assert!(svt.contains("film-grain-denoise=1"));
    assert!(svt.contains("sharpness=2"));
    assert!(svt.contains("enable-variance-boost=1"));
    assert!(svt.contains("variance-boost-strength=2"));
    assert!(svt.contains("variance-boost-curve=1"));

    // 4. Custom preset with -filter:v alias receives crop cleanly and skips metadata strip
    let mut custom_opts = PresetOptions {
        preserve_metadata: false,
        ..Default::default()
    };
    custom_opts.custom_slots[0].ffmpeg_args = "-c:v libx264 -filter:v scale=1280:-2".into();
    custom_opts.custom_slots[0].apply_crop = true;
    let crop = CropRect {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        preset: None,
    };
    let cmd_c = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::Custom1,
        &custom_opts,
        &TrimPlan::default(),
        &CommandExtras {
            crop: Some(&crop),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(5.0),
    )
    .unwrap();
    let fv_idx = cmd_c.args.iter().position(|a| a == "-filter:v").unwrap();
    assert!(cmd_c.args[fv_idx + 1].contains("crop="));
    assert!(!cmd_c.args.iter().any(|a| a == "+bitexact"));
}

#[test]
fn broadcast_mxf_and_split_to_mono_splice_audio_filters_without_af_conflict() {
    use crate::loudness::{LoudnessConfig, LoudnessTarget};
    use crate::metadata::{AudioStream, MediaMetadata, VideoStream};

    let mut meta = MediaMetadata::default();
    meta.video_streams.push(VideoStream {
        width: Some(1920),
        height: Some(1080),
        ..Default::default()
    });
    meta.audio_streams.push(AudioStream {
        index: Some(0),
        codec: Some("pcm_s24le".into()),
        channels: Some(2),
        sample_rate: Some(48_000),
        ..Default::default()
    });

    let loud = LoudnessConfig {
        target: LoudnessTarget::EbuR128,
        ..Default::default()
    };
    let adj = MediaAdjustments {
        audio_gain_db: 3.0,
        ..Default::default()
    };

    // 1. Broadcast MXF (TvAvcIntra) with loudnorm + gain must NOT emit `-af` alongside `-filter_complex`
    let mxf_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mxf"),
        ExportPreset::TvAvcIntra,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&meta),
            adjustments: Some(&adj),
            loudness: Some(&loud),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(!mxf_cmd.args.iter().any(|a| a == "-af"));
    let fc_idx = mxf_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
    let fc = &mxf_cmd.args[fc_idx + 1];
    assert!(fc.contains("volume=3.00dB"));
    assert!(fc.contains("loudnorm="));
    // volume must run BEFORE loudnorm (FIFO order) so EBU R128 loudness & true-peak hold
    assert!(
        fc.find("volume=3.00dB").unwrap() < fc.find("loudnorm=").unwrap(),
        "volume must precede loudnorm in broadcast MXF graph: {fc}"
    );

    // 2. SplitToMono with loudnorm must splice upstream of channelsplit without `-af`
    let routing = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::SplitToMono {
            stream_index: 0,
            layout: "stereo".into(),
        }),
        ..Default::default()
    };
    let split_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&meta),
            audio_routing: Some(&routing),
            loudness: Some(&loud),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(!split_cmd.args.iter().any(|a| a == "-af"));
    let sfc_idx = split_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
    let sfc = &split_cmd.args[sfc_idx + 1];
    assert!(sfc.find("loudnorm=").unwrap() < sfc.find("channelsplit=").unwrap());

    // 3. MergeToStereo with 2 mono streams uses c0=c0|c1=c1 (never invalid c2/c3)
    let mut mono_meta = MediaMetadata::default();
    mono_meta.audio_streams.push(AudioStream {
        index: Some(0),
        codec: Some("pcm_s24le".into()),
        channels: Some(1),
        ..Default::default()
    });
    mono_meta.audio_streams.push(AudioStream {
        index: Some(1),
        codec: Some("pcm_s24le".into()),
        channels: Some(1),
        ..Default::default()
    });
    let merge_routing = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::MergeToStereo(vec![0, 1])),
        ..Default::default()
    };
    let merge_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            source_metadata: Some(&mono_meta),
            audio_routing: Some(&merge_routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    let mfc_idx = merge_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
    let mfc = &merge_cmd.args[mfc_idx + 1];
    assert!(mfc.contains("pan=stereo|c0=c0|c1=c1"));
    assert!(!mfc.contains("c2"));
}

#[test]
fn emits_hdr_tonemap_lut3d_color_eq_cfr_fps_and_full_size_gif() {
    use crate::adjustments::{HdrTonemapAlgorithm, TargetFrameRate};
    let adj = MediaAdjustments {
        hdr_tonemap: HdrTonemapAlgorithm::Hable,
        lut_path: Some(PathBuf::from("/tmp/slog3_rec709.cube")),
        brightness: 0.1,
        contrast: 1.15,
        saturation: 1.1,
        gamma: 1.05,
        target_fps: TargetFrameRate::Fps23976,
        ..Default::default()
    };
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/hdr.mov"),
        Path::new("/out/sdr.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            adjustments: Some(&adj),
            ..Default::default()
        },
        Some((3840, 2160)),
        Some(10.0),
    )
    .unwrap();
    let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
    let vf = &cmd.args[vf_idx + 1];
    assert!(vf.contains("tonemap=hable"));
    assert!(vf.contains("lut3d=file='/tmp/slog3_rec709.cube'"));
    assert!(vf.contains("eq=brightness=0.100:contrast=1.150:saturation=1.100:gamma=1.050"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-r" && w[1] == "24000/1001"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-fps_mode" && w[1] == "cfr"));

    // GIF respects max_dimension=900 instead of silently clamping to 480
    let mut gif_opts = PresetOptions {
        animated_still_format: AnimatedStillFormat::Gif,
        ..Default::default()
    };
    gif_opts.animated_still.max_dimension = 900;
    let gif_cmd = FfmpegCommandBuilder::build(
        Path::new("/in/clip.mp4"),
        Path::new("/out/clip.gif"),
        ExportPreset::AnimatedStill,
        &gif_opts,
        &TrimPlan::default(),
        Some(4.0),
    )
    .unwrap();
    let gvf_idx = gif_cmd.args.iter().position(|a| a == "-vf").unwrap();
    assert!(gif_cmd.args[gvf_idx + 1].contains("900"));
    assert!(!gif_cmd.args[gvf_idx + 1].contains("scale=480:-1"));
}

#[test]
fn subtitle_routing_muxes_multiple_embedded_and_external_tracks_with_language_metadata_and_burn_in() {
    use crate::metadata::SubtitleStream;
    use crate::subtitle_routing::SubtitleRoutingConfig;

    let streams = vec![
        SubtitleStream {
            codec: Some("hdmv_pgs_subtitle".into()),
            language: Some("eng".into()),
            ..Default::default()
        },
        SubtitleStream {
            codec: Some("subrip".into()),
            language: Some("nor".into()),
            title: Some("Norwegian".into()),
            is_default: true,
            ..Default::default()
        },
    ];
    let mut routing = SubtitleRoutingConfig::from_streams(&streams, true);
    routing.add_external_file(
        PathBuf::from("/tmp/movie.eng.srt"),
        Some("eng"),
        Some("English CC".into()),
    );
    routing.add_external_file(
        PathBuf::from("/tmp/movie.deu.srt"),
        Some("deu"),
        Some("German".into()),
    );
    // Mark German external file as Burn-In
    routing.toggle_burn_in(3);
    // Make English external track default + forced
    routing.toggle_default(2);
    routing.toggle_forced(2);

    // MP4 output should skip bitmap PGS (#0), mux embedded text (#1) + external eng (#2), and burn in deu (#3)
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/movie.mkv"),
        Path::new("/out/movie.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            subtitle_routing: Some(&routing),
            source_subtitle_codecs: vec!["hdmv_pgs_subtitle".into(), "subrip".into()],
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(60.0),
    )
    .unwrap();

    let vf_idx = cmd.args.iter().position(|a| a == "-vf").unwrap();
    assert!(
        cmd.args[vf_idx + 1].contains("subtitles=filename='/tmp/movie.deu.srt'"),
        "Burn-in track must be injected into -vf, got: {}",
        cmd.args[vf_idx + 1]
    );
    assert!(cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:1?"));
    assert!(!cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "0:s:0?"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-map" && w[1] == "1:0"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-c:s:0" && w[1] == "mov_text"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-c:s:1" && w[1] == "mov_text"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:0" && w[1] == "language=nor"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:0" && w[1] == "title=Norwegian"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-disposition:s:0" && w[1] == "0"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:1" && w[1] == "language=eng"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-metadata:s:s:1" && w[1] == "title=English CC"));
    assert!(cmd.args.windows(2).any(|w| w[0] == "-disposition:s:1" && w[1] == "default+forced"));

    // Strip all omits everything
    let mut stripped = routing.clone();
    stripped.strip_all = true;
    let strip_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/movie.mkv"),
        Path::new("/out/movie.mp4"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            subtitle_routing: Some(&stripped),
            keep_subtitles: true,
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(60.0),
    )
    .unwrap();
    assert!(!strip_cmd.args.iter().any(|a| a.starts_with("-c:s")));
    assert!(!strip_cmd.args.iter().any(|a| a.contains("subtitles=")));
}

#[test]
fn per_track_audio_copy_promotes_with_af_and_stream_copy_honors_mixdown() {
    use crate::audio_routing::{
        AudioRoutingConfig, AudioTrackEncoding, AudioTrackRoute, ChannelDownmix,
    };
    use crate::loudness::LoudnessTarget;

    let mut routing = AudioRoutingConfig {
        tracks: vec![
            AudioTrackRoute {
                source_audio_index: 0,
                enabled: true,
                downmix: ChannelDownmix::Original,
                encoding: AudioTrackEncoding::Copy,
                custom_title: None,
                mca_audio_element: None,
                mca_override: Default::default(),
            },
            AudioTrackRoute {
                source_audio_index: 1,
                enabled: true,
                downmix: ChannelDownmix::Original,
                encoding: AudioTrackEncoding::Copy,
                custom_title: None,
                mca_audio_element: None,
                mca_override: Default::default(),
            },
        ],
        ..Default::default()
    };
    let mut opts = PresetOptions::default();
    opts.loudness.target = LoudnessTarget::EbuR128;
    opts.loudness.two_pass = false;

    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::H264,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            loudness: Some(&opts.loudness),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    // Per-track `-c:a:0 copy` / `-c:a:1 copy` must be promoted to `aac` when `-af loudnorm` is present
    assert!(cmd.args.iter().any(|a| a == "-af"));
    assert!(!cmd.args.windows(2).any(|w| w[0].starts_with("-c:a:") && w[1] == "copy"));
    assert!(cmd.args.windows(2).any(|w| w == ["-c:a:0", "aac"]));
    assert!(cmd.args.windows(2).any(|w| w == ["-c:a:1", "aac"]));

    // StreamCopy with mixdown_to_stereo emits amix + AAC 256k
    routing.mixdown_to_stereo = true;
    let sc_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mov"),
        ExportPreset::StreamCopy,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    let fc_idx = sc_cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
    assert!(sc_cmd.args[fc_idx + 1].contains("amix=inputs=2"));
    assert!(sc_cmd.args.windows(2).any(|w| w == ["-c:a:0", "aac"]));
    assert!(sc_cmd.args.windows(2).any(|w| w == ["-b:a:0", "256k"]));
}

#[test]
fn vaapi_inserts_untagged_sdr_color_scale_before_hwupload() {
    let mut args = vec![
        "-vf".to_string(),
        "scale=1920:1080,format=nv12,hwupload".to_string(),
    ];
    FfmpegCommandBuilder::append_video_filter(
        &mut args,
        "scale=in_color_matrix=bt601:out_color_matrix=bt709",
    );
    let vf = &args[1];
    let color_pos = vf.find("out_color_matrix=bt709").unwrap();
    let hw_pos = vf.find("format=nv12,hwupload").unwrap();
    assert!(color_pos < hw_pos, "color scale must precede hwupload: {vf}");
}

#[test]
fn custom_preset_preserves_video_and_audio_when_adding_explicit_maps() {
    use crate::audio_routing::{AudioTrackEncoding, AudioTrackRoute, ChannelDownmix};

    let mut opts = PresetOptions::default();
    opts.custom_slots[0].apply_audio_routing = true;

    // 1. Custom1 + keep_subtitles must map video & audio before mapping subtitles
    let sub_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mkv"),
        Path::new("/out/clip.mkv"),
        ExportPreset::Custom1,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            keep_subtitles: true,
            source_subtitle_codecs: vec!["subrip".into()],
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:v:0?"]));
    assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:a?"]));
    assert!(sub_cmd.args.windows(2).any(|w| w == ["-map", "0:s?"]));

    // 2. Custom1 + audio_routing must still map primary video
    let routing = AudioRoutingConfig {
        tracks: vec![AudioTrackRoute {
            source_audio_index: 0,
            enabled: true,
            downmix: ChannelDownmix::default(),
            encoding: AudioTrackEncoding::default(),
            custom_title: None,
            mca_override: Default::default(),
            mca_audio_element: None,
        }],
        mixdown_to_stereo: true,
        ..Default::default()
    };
    let route_cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mov"),
        Path::new("/out/clip.mp4"),
        ExportPreset::Custom1,
        &opts,
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(route_cmd.args.windows(2).any(|w| w == ["-map", "0:v:0?"]));
}

#[test]
fn stream_copy_mkv_attachments_avoid_duplicates_and_preserve_fonts_with_audio_routing() {
    use crate::audio_routing::{AudioTrackEncoding, AudioTrackRoute, ChannelDownmix};
    use crate::preset::StreamCopyContainer;

    let strip_opts = PresetOptions {
        stream_copy_container: StreamCopyContainer::Mkv,
        ..Default::default()
    };
    let strip_edits = MetadataEdits {
        strip_existing_metadata: true,
        ..Default::default()
    };

    // 1. StreamCopy + `-map 0` + `-map_metadata -1` must restore tags without re-mapping `0:t:N`
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mkv"),
        Path::new("/out/clip.mkv"),
        ExportPreset::StreamCopy,
        &strip_opts,
        &TrimPlan::default(),
        &CommandExtras {
            keep_subtitles: true,
            source_subtitle_codecs: vec!["ass".into()],
            source_attachment_count: Some(2),
            metadata_edits: Some(&strip_edits),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd.args.windows(2).any(|w| w == ["-map", "0"]));
    assert!(
        !cmd.args.windows(2).any(|w| w[0] == "-map" && w[1].starts_with("0:t:")),
        "must not duplicate 0:t:N under -map 0: {:?}",
        cmd.args
    );
    assert!(cmd.args.windows(2).any(|w| w == ["-map_metadata:s:t:0", "0:s:t:0"]));
    assert!(cmd.args.windows(2).any(|w| w == ["-map_metadata:s:t:1", "0:s:t:1"]));

    // 2. StreamCopy + custom audio routing (replaces `-map 0`) + preserve metadata must copy fonts
    let keep_opts = PresetOptions {
        stream_copy_container: StreamCopyContainer::Mkv,
        ..Default::default()
    };
    let routing = AudioRoutingConfig {
        tracks: vec![AudioTrackRoute {
            source_audio_index: 0,
            enabled: true,
            downmix: ChannelDownmix::default(),
            encoding: AudioTrackEncoding::default(),
            custom_title: None,
            mca_override: Default::default(),
            mca_audio_element: None,
        }],
        mute_all: false,
        mixdown_to_stereo: true,
        ..Default::default()
    };
    let cmd2 = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/clip.mkv"),
        Path::new("/out/clip.mkv"),
        ExportPreset::StreamCopy,
        &keep_opts,
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing),
            keep_subtitles: true,
            source_subtitle_codecs: vec!["ass".into()],
            source_attachment_count: Some(2),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(cmd2.args.windows(2).any(|w| w == ["-map", "0:t?"]));
    assert!(cmd2.args.windows(2).any(|w| w == ["-c:t", "copy"]));
}

#[test]
fn split_to_mono_handles_mono_and_surround_and_audio_only_accepts_channel_ops() {
    // 1. Mono SplitToMono must not request 2 outputs from channelsplit
    let routing_mono = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::SplitToMono {
            stream_index: 0,
            layout: "mono".into(),
        }),
        ..Default::default()
    };
    let cmd_mono = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/mono.wav"),
        Path::new("/out/mono.wav"),
        ExportPreset::AudioOnly,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing_mono),
            ..Default::default()
        },
        None,
        Some(5.0),
    )
    .unwrap();
    let fc_idx = cmd_mono.args.iter().position(|a| a == "-filter_complex").unwrap();
    assert!(!cmd_mono.args[fc_idx + 1].contains("channelsplit"));
    assert!(cmd_mono.args[fc_idx + 1].contains("aformat=channel_layouts=mono[amc_aout]"));

    // 2. 5.1 SplitToMono emits all 6 mono outputs instead of truncating to 2
    let routing_51 = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::SplitToMono {
            stream_index: 0,
            layout: "5.1(side)".into(),
        }),
        ..Default::default()
    };
    let cmd_51 = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/surround.mov"),
        Path::new("/out/surround.mov"),
        ExportPreset::H264,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            audio_routing: Some(&routing_51),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    for ch in 0..6 {
        assert!(
            cmd_51.args.windows(2).any(|w| w == ["-map", &format!("[ch{ch}]")]),
            "missing mono output [ch{ch}] in {:?}",
            cmd_51.args
        );
    }

    // 3. Subtitle burn-in path with `=` uses explicit `filename=`
    let mut sub = SubtitleAttachment::new(PathBuf::from("/tmp/watch?v=dQw4w9WgXcQ.srt"));
    sub.mode = SubtitleMode::BurnIn;
    assert!(
        sub.ffmpeg_burn_filter()
            .starts_with("subtitles=filename='/tmp/watch?v=dQw4w9WgXcQ.srt':")
    );

    // 4. build_metadata_remux emits +use_metadata_tags and disables tmcd on MOV/MP4
    let edits = MetadataEdits {
        title: Some("Master".into()),
        timecode_mode: TimecodeMode::Disable,
        ..Default::default()
    };
    let remux = FfmpegCommandBuilder::build_metadata_remux(
        Path::new("/in/src.mov"),
        Path::new("/out/dst.mov"),
        &edits,
        Some(10.0),
    );
    assert!(remux.args.windows(2).any(|w| w == ["-movflags", "+use_metadata_tags"]));
    assert!(remux.args.windows(2).any(|w| w == ["-write_tmcd", "0"]));
    assert!(remux.args.windows(2).any(|w| w == ["-map", "-0:d?"]));
}

#[test]
fn broadcast_mxf_with_replacement_audio_strips_ac_and_splices_filters() {
    let adj = MediaAdjustments {
        replacement_audio_path: Some(PathBuf::from("/tmp/voiceover.wav")),
        replacement_audio_mode: ReplacementAudioMode::Replace,
        ..Default::default()
    };
    let cmd = FfmpegCommandBuilder::build_with_extras(
        Path::new("/in/src.mov"),
        Path::new("/out/dst.mxf"),
        ExportPreset::TvAvcIntra,
        &PresetOptions::default(),
        &TrimPlan::default(),
        &CommandExtras {
            adjustments: Some(&adj),
            ..Default::default()
        },
        Some((1920, 1080)),
        Some(10.0),
    )
    .unwrap();
    assert!(
        !cmd.args.iter().any(|a| a == "-ac"),
        "global -ac must be stripped for broadcast mono split: {:?}",
        cmd.args
    );
    assert!(
        !cmd.args.iter().any(|a| a == "-af"),
        "-af must not coexist with -filter_complex: {:?}",
        cmd.args
    );
    let fc_idx = cmd.args.iter().position(|a| a == "-filter_complex").unwrap();
    let fc = &cmd.args[fc_idx + 1];
    assert!(fc.contains("[1:a:0]"), "expected [1:a:0] in {fc}");
    assert!(fc.contains("atrim="), "expected spliced atrim in {fc}");
}

#[test]
fn h264_h265_av1_and_vp9_each_read_their_own_encoder_settings() {
    let mut opts = PresetOptions::default();
    opts.web_codec_mut(ExportPreset::H264).unwrap().quality = CodecQualityLevel::High;
    opts.web_codec_mut(ExportPreset::H265).unwrap().quality = CodecQualityLevel::Compact;
    {
        let av1 = opts.web_codec_mut(ExportPreset::Av1).unwrap();
        av1.quality = CodecQualityLevel::Balanced;
        av1.resolution_limit = CodecResolutionLimit::R720;
        av1.audio_bitrate = crate::preset::AudioBitrate::K320;
        av1.container = CodecContainer::Mkv;
    }
    // The shared fields now only drive VP9 here.
    opts.quality = CodecQualityLevel::Good;

    let build = |preset: ExportPreset| {
        let out = format!("/tmp/out.{}", preset.output_extension(&opts, None));
        FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mov"),
            Path::new(&out),
            preset,
            &opts,
            &TrimPlan::default(),
            Some(10.0),
        )
        .unwrap()
        .args
    };
    let value_after = |args: &[String], flag: &str| {
        args.windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].clone())
            .unwrap_or_else(|| panic!("missing {flag} in {args:?}"))
    };

    let h264 = build(ExportPreset::H264);
    assert_eq!(value_after(&h264, "-crf"), CodecQualityLevel::High.h264_crf().to_string());
    assert_eq!(value_after(&h264, "-b:a"), "192k");

    let h265 = build(ExportPreset::H265);
    assert_eq!(value_after(&h265, "-crf"), CodecQualityLevel::Compact.h265_crf().to_string());

    let av1 = build(ExportPreset::Av1);
    assert_eq!(value_after(&av1, "-crf"), CodecQualityLevel::Balanced.av1_crf().to_string());
    assert!(value_after(&av1, "-vf").contains("min(720,"));
    assert_eq!(value_after(&av1, "-b:a"), "320k");
    assert!(!av1.iter().any(|a| a == "+faststart"), "MKV must not get faststart");
    assert_eq!(ExportPreset::Av1.output_extension(&opts, None), "mkv");
    assert_eq!(ExportPreset::H264.output_extension(&opts, None), "mp4");
    assert_eq!(opts.effective_resolution_label(ExportPreset::Av1).as_deref(), Some("720p"));
    assert_eq!(opts.effective_resolution_label(ExportPreset::H264), None);

    let vp9 = build(ExportPreset::Vp9);
    assert_eq!(value_after(&vp9, "-crf"), CodecQualityLevel::Good.av1_crf().to_string());
    assert_eq!(value_after(&vp9, "-b:a"), "192k");
}

#[test]
fn audio_only_uses_its_own_bitrate_and_mp4_codec() {
    let build = |opts: &PresetOptions, out: &str| {
        FfmpegCommandBuilder::build(
            Path::new("/tmp/in.mov"),
            Path::new(out),
            ExportPreset::AudioOnly,
            opts,
            &TrimPlan::default(),
            Some(10.0),
        )
        .unwrap()
        .args
    };
    let has = |args: &[String], flag: &str, value: &str| {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    };

    let mut opts = PresetOptions {
        audio_only_format: AudioOnlyFormat::Aac,
        audio_only_bitrate: Some(crate::preset::AudioBitrate::K320),
        ..Default::default()
    };
    let m4a = build(&opts, "/tmp/out.m4a");
    assert!(has(&m4a, "-b:a", "320k"), "{m4a:?}");

    opts.audio_only_format = AudioOnlyFormat::Mp4Aac;
    opts.audio_only_mp4_codec = crate::preset::AudioOnlyMp4Codec::Pcm24;
    let mp4_pcm = build(&opts, "/tmp/out.mp4");
    assert!(has(&mp4_pcm, "-c:a", "pcm_s24le"), "{mp4_pcm:?}");
    assert!(!mp4_pcm.iter().any(|a| a == "-b:a"), "PCM takes no bitrate: {mp4_pcm:?}");

    opts.audio_only_mp4_codec = crate::preset::AudioOnlyMp4Codec::Aac;
    let mp4_aac = build(&opts, "/tmp/out.mp4");
    assert!(has(&mp4_aac, "-c:a", "aac") && has(&mp4_aac, "-b:a", "320k"), "{mp4_aac:?}");

    // Older settings without an Audio Only bitrate keep using the shared bitrate.
    opts.audio_only_bitrate = None;
    opts.audio_bitrate = crate::preset::AudioBitrate::K128;
    assert!(has(&build(&opts, "/tmp/out.mp4"), "-b:a", "128k"));
}

#[test]
fn waveform_and_stream_copy_follow_h264_settings_not_vp9() {
    use crate::preset::{AudioBitrate, EncodingSpeed};
    let routing = AudioRoutingConfig {
        channel_operation: Some(AudioChannelOperation::MergeToStereo(vec![0, 1])),
        ..Default::default()
    };
    let build = |preset: ExportPreset, opts: &PresetOptions| {
        // Stream Copy re-encodes audio to AAC when channels are merged.
        let routing = (preset == ExportPreset::StreamCopy).then_some(&routing);
        FfmpegCommandBuilder::build_with_extras(
            Path::new("/in/clip.mov"),
            Path::new("/out/clip.mp4"),
            preset,
            opts,
            &TrimPlan::default(),
            &CommandExtras {
                audio_routing: routing,
                ..Default::default()
            },
            Some((1920, 1080)),
            Some(10.0),
        )
        .unwrap()
        .args
    };
    let base = PresetOptions::default();
    // VP9's settings pane edits the shared audio bitrate and quality.
    let mut vp9_edited = base.clone();
    vp9_edited.audio_bitrate = AudioBitrate::K320;
    vp9_edited.quality = CodecQualityLevel::Compact;
    let mut h264_edited = base.clone();
    let h264 = h264_edited.web_codec_mut(ExportPreset::H264).unwrap();
    h264.audio_bitrate = AudioBitrate::K128;
    h264.speed = EncodingSpeed::Slow;

    for preset in [ExportPreset::WaveformVideo, ExportPreset::StreamCopy] {
        let before = build(preset, &base);
        assert!(before.windows(2).any(|w| w == ["-b:a", "192k"]), "{preset:?}: {before:?}");
        assert_eq!(before, build(preset, &vp9_edited), "{preset:?} must not follow VP9");
        let after = build(preset, &h264_edited);
        assert!(after.windows(2).any(|w| w == ["-b:a", "128k"]), "{preset:?}: {after:?}");
    }
    let waveform = build(ExportPreset::WaveformVideo, &h264_edited);
    assert!(
        waveform
            .windows(2)
            .any(|w| w == ["-preset", EncodingSpeed::Slow.x26x_preset()])
    );
    // VP9 itself still reads the shared fields.
    let vp9 = build(ExportPreset::Vp9, &vp9_edited);
    assert!(vp9.windows(2).any(|w| w == ["-b:a", "320k"]), "{vp9:?}");
}
