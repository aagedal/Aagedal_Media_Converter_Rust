use super::FfmpegCommandBuilder;
use super::filters::parse_hex_to_ffmpeg;
use crate::preset::{
    AnimatedStillFormat, AudioOnlyFormat, CodecContainer, DnxHrContainer, ExportPreset,
    HardwareAccel, PresetOptions, ProxyCodec, TvFramerateMode, parse_shell_args,
};

impl FfmpegCommandBuilder {
    pub(super) fn append_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        waveform_bg_input_idx: Option<usize>,
    ) {
        match preset {
            ExportPreset::VideoLoop
            | ExportPreset::VideoLoopWithSound
            | ExportPreset::H264
            | ExportPreset::H265
            | ExportPreset::Av1
            | ExportPreset::Av2
            | ExportPreset::Vp9 => Self::append_web_video_preset_args(args, preset, options),
            ExportPreset::ProRes
            | ExportPreset::DnxHr
            | ExportPreset::CineForm
            | ExportPreset::LosslessFfv1
            | ExportPreset::Proxy => Self::append_editing_preset_args(args, preset, options),
            ExportPreset::TvHevc | ExportPreset::TvAvcIntra | ExportPreset::XdcamHd422 => {
                Self::append_broadcast_preset_args(args, preset, options)
            }
            ExportPreset::StreamCopy
            | ExportPreset::AudioOnly
            | ExportPreset::AnimatedStill
            | ExportPreset::WaveformVideo
            | ExportPreset::ImageSequence
            | ExportPreset::Dcp
            | ExportPreset::Imf
            | ExportPreset::Custom1
            | ExportPreset::Custom2
            | ExportPreset::Custom3
            | ExportPreset::Custom4
            | ExportPreset::Custom5
            | ExportPreset::Custom6
            | ExportPreset::Custom7
            | ExportPreset::Custom8
            | ExportPreset::Custom9
            | ExportPreset::Custom10 => {
                Self::append_specialized_preset_args(args, preset, options, waveform_bg_input_idx)
            }
        }
    }

    fn append_web_video_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
    ) {
        match preset {
            ExportPreset::VideoLoop => {
                args.extend([
                    "-bitexact".into(),
                    "-bsf:v".into(),
                    "filter_units=remove_types=6".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-movflags".into(),
                    "+faststart".into(),
                    "-preset".into(),
                    "slow".into(),
                    "-crf".into(),
                    "23".into(),
                    "-minrate".into(),
                    "3000k".into(),
                    "-maxrate".into(),
                    "9000k".into(),
                    "-bufsize".into(),
                    "18000k".into(),
                    "-profile:v".into(),
                    "main".into(),
                    "-level:v".into(),
                    "4.0".into(),
                    "-an".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(Some(1080)),
                ]);
            }
            ExportPreset::VideoLoopWithSound => {
                args.extend([
                    "-bitexact".into(),
                    "-bsf:v".into(),
                    "filter_units=remove_types=6".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-movflags".into(),
                    "+faststart".into(),
                    "-preset".into(),
                    "slow".into(),
                    "-crf".into(),
                    "23".into(),
                    "-minrate".into(),
                    "3000k".into(),
                    "-maxrate".into(),
                    "9000k".into(),
                    "-bufsize".into(),
                    "18000k".into(),
                    "-profile:v".into(),
                    "main".into(),
                    "-level:v".into(),
                    "4.0".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    "128k".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(Some(1080)),
                ]);
            }
            ExportPreset::H264 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "h264_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                            "-profile:v".into(),
                            "high".into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "h264_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.h264_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "h264_vaapi".into(),
                            "-qp".into(),
                            options.quality.h264_crf().to_string(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "h264_qsv".into(),
                            "-global_quality".into(),
                            options.quality.h264_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-pix_fmt".into(),
                            "nv12".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "h264_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.h264_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.h264_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx264".into(),
                            "-crf".into(),
                            options.quality.h264_crf().to_string(),
                            "-preset".into(),
                            options.speed.x26x_preset().into(),
                            "-profile:v".into(),
                            "high".into(),
                            "-pix_fmt".into(),
                            "yuv420p".into(),
                        ]);
                    }
                }
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
            }
            ExportPreset::H265 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_videotoolbox".into(),
                            "-q:v".into(),
                            options.quality.videotoolbox_qv().to_string(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.h265_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_vaapi".into(),
                            "-qp".into(),
                            options.quality.h265_crf().to_string(),
                            "-tag:v".into(),
                            "hvc1".into(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_qsv".into(),
                            "-global_quality".into(),
                            options.quality.h265_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "hevc_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.h265_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.h265_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Software => {
                        args.extend([
                            "-c:v".into(),
                            "libx265".into(),
                            "-crf".into(),
                            options.quality.h265_crf().to_string(),
                            "-preset".into(),
                            options.speed.x26x_preset().into(),
                            "-tag:v".into(),
                            "hvc1".into(),
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                        ]);
                    }
                }
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
            }
            ExportPreset::Av1 => {
                match options.hardware_accel.effective_for_current_platform() {
                    HardwareAccel::Nvenc => {
                        args.extend([
                            "-c:v".into(),
                            "av1_nvenc".into(),
                            "-rc".into(),
                            "vbr".into(),
                            "-cq".into(),
                            options.quality.av1_crf().to_string(),
                            "-b:v".into(),
                            "0".into(),
                            "-preset".into(),
                            options.speed.nvenc_preset().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Vaapi => {
                        args.extend([
                            "-c:v".into(),
                            "av1_vaapi".into(),
                            "-qp".into(),
                            options.quality.av1_crf().to_string(),
                        ]);
                    }
                    HardwareAccel::Qsv => {
                        args.extend([
                            "-c:v".into(),
                            "av1_qsv".into(),
                            "-global_quality".into(),
                            options.quality.av1_crf().to_string(),
                            "-preset".into(),
                            options.speed.qsv_preset().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Amf => {
                        args.extend([
                            "-c:v".into(),
                            "av1_amf".into(),
                            "-rc".into(),
                            "cqp".into(),
                            "-qp_i".into(),
                            options.quality.av1_crf().to_string(),
                            "-qp_p".into(),
                            options.quality.av1_crf().to_string(),
                            "-quality".into(),
                            options.speed.amf_quality().into(),
                            "-pix_fmt".into(),
                            "p010le".into(),
                        ]);
                    }
                    HardwareAccel::Software | HardwareAccel::VideoToolbox => {
                        args.extend([
                            "-c:v".into(),
                            "libsvtav1".into(),
                            "-crf".into(),
                            options.quality.av1_crf().to_string(),
                            "-preset".into(),
                            options.speed.svtav1_preset().to_string(),
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                        ]);
                        let mut svt_params =
                            vec![format!("tune={}", options.av1_tune.svtav1_value())];
                        if options.av1_film_grain > 0 {
                            svt_params
                                .push(format!("film-grain={}", options.av1_film_grain.min(50)));
                            if options.av1_film_grain_denoise {
                                svt_params.push("film-grain-denoise=1".into());
                            }
                        }
                        if options.av1_sharpness != 0 {
                            svt_params
                                .push(format!("sharpness={}", options.av1_sharpness.clamp(-7, 7)));
                        }
                        if options.av1_variance_boost > 0 {
                            svt_params.push("enable-variance-boost=1".into());
                            svt_params.push(format!(
                                "variance-boost-strength={}",
                                options.av1_variance_boost.clamp(1, 4)
                            ));
                            svt_params.push(format!(
                                "variance-boost-curve={}",
                                options.av1_variance_boost_curve.min(4)
                            ));
                        }
                        if options.av1_fast_decode {
                            svt_params.push("fast-decode=1".into());
                        }
                        args.extend(["-svtav1-params".into(), svt_params.join(":")]);
                    }
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                ]);
                Self::append_audio_args(args, options.audio_format, options.container, options);
                args.extend(["-map".into(), "0:a?".into()]);
                if options.container != CodecContainer::Mkv {
                    args.extend(["-movflags".into(), "+faststart".into()]);
                }
            }
            ExportPreset::Av2 => {
                // Full AV2 pipeline runs via `amc_media::av2` (ffmpeg -> y4m | avmenc -> ivf/mkv).
                // Emit a readable preview command when displayed in the Inspector.
                let bit_depth = options.av2.bit_depth.resolve(None);
                let pix = if bit_depth >= 10 {
                    "yuv420p10le"
                } else {
                    "yuv420p"
                };
                args.extend([
                    "-map".into(),
                    "0:v:0".into(),
                    "-an".into(),
                    "-vf".into(),
                    Self::desqueeze_filter(options.av2.resolution_limit.max_short_edge()),
                    "-pix_fmt".into(),
                    pix.into(),
                    "-f".into(),
                    "yuv4mpegpipe".into(),
                    "-strict".into(),
                    "-1".into(),
                ]);
            }
            ExportPreset::Vp9 => {
                args.extend([
                    "-pix_fmt".into(),
                    options.vp9_bit_depth.pixel_format().into(),
                    "-c:v".into(),
                    "libvpx-vp9".into(),
                    "-profile:v".into(),
                    options.vp9_bit_depth.profile().into(),
                    "-crf".into(),
                    options.quality.av1_crf().to_string(),
                    "-b:v".into(),
                    "0".into(),
                    "-row-mt".into(),
                    "1".into(),
                ]);
                for a in options.vp9_speed.ffmpeg_args() {
                    args.push((*a).into());
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.resolution_limit.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "libopus".into(),
                    "-b:a".into(),
                    options.audio_bitrate.ffmpeg_value().into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            _ => unreachable!("non-web preset routed to append_web_video_preset_args"),
        }
    }

    fn append_editing_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
    ) {
        match preset {
            ExportPreset::ProRes => {
                if options.hardware_accel.effective_for_current_platform()
                    == HardwareAccel::VideoToolbox
                {
                    args.extend([
                        "-pix_fmt".into(),
                        options.prores_profile.videotoolbox_pixel_format().into(),
                        "-c:v".into(),
                        "prores_videotoolbox".into(),
                        "-profile:v".into(),
                        options.prores_profile.videotoolbox_name().into(),
                        "-allow_sw".into(),
                        "1".into(),
                    ]);
                } else {
                    args.extend([
                        "-pix_fmt".into(),
                        options.prores_profile.pixel_format().into(),
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        options.prores_profile.ks_profile_index().into(),
                    ]);
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(None),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::DnxHr => {
                args.extend([
                    "-pix_fmt".into(),
                    options.dnxhr_profile.pixel_format().into(),
                    "-c:v".into(),
                    "dnxhd".into(),
                    "-profile:v".into(),
                    options.dnxhr_profile.ffmpeg_profile().into(),
                    "-vf".into(),
                    Self::desqueeze_filter(None),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
                if options.dnxhr_container == DnxHrContainer::Mxf {
                    args.extend(["-ar".into(), "48000".into()]);
                }
            }
            ExportPreset::CineForm => {
                args.extend([
                    "-pix_fmt".into(),
                    options.cineform_profile.pixel_format().into(),
                    "-c:v".into(),
                    "cfhd".into(),
                    "-quality".into(),
                    options.cineform_quality.ffmpeg_name().into(),
                    "-vf".into(),
                    format!(
                        "{},pad=w=ceil(iw/16)*16:h=ih:x=(ow-iw)/2",
                        Self::desqueeze_filter(None)
                    ),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::LosslessFfv1 => {
                args.extend([
                    "-c:v".into(),
                    "ffv1".into(),
                    "-level".into(),
                    "3".into(),
                    "-coder".into(),
                    "1".into(),
                    "-context".into(),
                    "1".into(),
                    "-slicecrc".into(),
                    "1".into(),
                    "-c:a".into(),
                    "pcm_f64le".into(),
                    "-map".into(),
                    "0:v:0?".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            ExportPreset::Proxy => {
                let hw = options.hardware_accel.effective_for_current_platform();
                match options.proxy_codec {
                    ProxyCodec::Hevc => match hw {
                        HardwareAccel::VideoToolbox => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_videotoolbox".into(),
                                "-q:v".into(),
                                "55".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Nvenc => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_nvenc".into(),
                                "-rc".into(),
                                "vbr".into(),
                                "-cq".into(),
                                "26".into(),
                                "-b:v".into(),
                                "0".into(),
                                "-preset".into(),
                                "p3".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Vaapi => {
                            args.extend([
                                "-c:v".into(),
                                "hevc_vaapi".into(),
                                "-qp".into(),
                                "26".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Qsv => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_qsv".into(),
                                "-global_quality".into(),
                                "26".into(),
                                "-preset".into(),
                                "faster".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Amf => {
                            args.extend([
                                "-pix_fmt".into(),
                                "p010le".into(),
                                "-c:v".into(),
                                "hevc_amf".into(),
                                "-rc".into(),
                                "cqp".into(),
                                "-qp_i".into(),
                                "26".into(),
                                "-qp_p".into(),
                                "26".into(),
                                "-quality".into(),
                                "speed".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                        HardwareAccel::Software => {
                            args.extend([
                                "-pix_fmt".into(),
                                "yuv420p10le".into(),
                                "-c:v".into(),
                                "libx265".into(),
                                "-crf".into(),
                                "26".into(),
                                "-preset".into(),
                                "fast".into(),
                                "-tag:v".into(),
                                "hvc1".into(),
                            ]);
                        }
                    },
                    ProxyCodec::ProRes => {
                        if hw == HardwareAccel::VideoToolbox {
                            args.extend([
                                "-pix_fmt".into(),
                                "p210le".into(),
                                "-c:v".into(),
                                "prores_videotoolbox".into(),
                                "-profile:v".into(),
                                "0".into(),
                                "-allow_sw".into(),
                                "1".into(),
                            ]);
                        } else {
                            args.extend([
                                "-pix_fmt".into(),
                                "yuv422p10le".into(),
                                "-c:v".into(),
                                "prores_ks".into(),
                                "-profile:v".into(),
                                "0".into(),
                            ]);
                        }
                    }
                    ProxyCodec::Dnxhd => {
                        args.extend([
                            "-pix_fmt".into(),
                            "yuv422p".into(),
                            "-c:v".into(),
                            "dnxhd".into(),
                            "-profile:v".into(),
                            "dnxhr_lb".into(),
                        ]);
                    }
                }
                args.extend([
                    "-vf".into(),
                    Self::desqueeze_filter(options.proxy_resolution.max_short_edge()),
                    "-map".into(),
                    "0:v:0".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
            }
            _ => unreachable!("non-editing preset routed to append_editing_preset_args"),
        }
    }

    fn append_broadcast_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
    ) {
        match preset {
            ExportPreset::TvHevc => {
                let vf = match options.tv_resolution.dimensions() {
                    Some((w, h)) => Self::desqueeze_forced_16x9(w, h),
                    None => Self::desqueeze_filter(None),
                };
                args.extend([
                    "-pix_fmt".into(),
                    "yuv422p10le".into(),
                    "-c:v".into(),
                    "libx265".into(),
                    "-b:v".into(),
                    options.tv_resolution.bitrate().into(),
                    "-tag:v".into(),
                    "hvc1".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                ]);
                Self::append_tv_vf_and_fps(args, vf, options.tv_framerate, true);
            }
            ExportPreset::TvAvcIntra => {
                // SMPTE RP 2027 AVC-Intra 50/100/200 supports HD (1080/720); clamp 4K to 1080p.
                // AVC-Intra Class 50 requires 4:2:0 10-bit (`high10`) at anamorphic 1440x1080 / 960x720 (SAR 4:3).
                let cls = options.avc_intra_class;
                let is_class_50 = cls == crate::preset::AvcIntraClass::Class50;
                let (sq_w, sq_h) = if matches!(options.tv_resolution.dimensions(), Some((1280, 720))) {
                    (1280, 720)
                } else {
                    (1920, 1080)
                };
                let (w, h) = match (sq_h, is_class_50) {
                    (720, true) => (960, 720),
                    (720, false) => (1280, 720),
                    (_, true) => (1440, 1080),
                    (_, false) => (1920, 1080),
                };
                // Fit/pad in square-pixel 16:9 first, then horizontally squeeze to anamorphic Class 50.
                let mut vf = Self::desqueeze_forced_16x9(sq_w, sq_h);
                if is_class_50 {
                    vf.push_str(&format!(",scale={w}:{h},setsar=4/3"));
                }
                let pix_fmt = if is_class_50 {
                    "yuv420p10le"
                } else {
                    "yuv422p10le"
                };
                let profile = if is_class_50 { "high10" } else { "high422" };
                args.extend([
                    "-pix_fmt".into(),
                    pix_fmt.into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-x264opts".into(),
                    format!(
                        "avcintra-class={}:colorprim=bt709:transfer=bt709:colormatrix=bt709:force-cfr=1",
                        cls.class_number()
                    ),
                    "-coder".into(),
                    "0".into(),
                    "-b:v".into(),
                    cls.bitrate().into(),
                    "-g".into(),
                    "1".into(),
                    "-bf".into(),
                    "0".into(),
                    "-profile:v".into(),
                    profile.into(),
                    "-level:v".into(),
                    "4.1".into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-ac".into(),
                    options.avc_intra_audio_channels.count().to_string(),
                ]);
                Self::append_tv_vf_and_fps(args, vf, options.tv_framerate, false);
            }
            ExportPreset::XdcamHd422 => {
                let fmt = options.xdcam_format;
                let (w, h) = fmt.dimensions();
                let mut vf = Self::desqueeze_forced_16x9(w, h);
                if let Some(field_rate) = fmt.field_rate() {
                    vf.push_str(&format!(
                        ",fps={field_rate},tinterlace=interleave_top,fieldorder=tff"
                    ));
                }
                args.extend([
                    "-pix_fmt".into(),
                    "yuv422p".into(),
                    "-c:v".into(),
                    "mpeg2video".into(),
                    "-profile:v".into(),
                    "0".into(),
                    "-level:v".into(),
                    "2".into(),
                    "-b:v".into(),
                    "50M".into(),
                    "-minrate".into(),
                    "50M".into(),
                    "-maxrate".into(),
                    "50M".into(),
                    "-bufsize".into(),
                    "17825792".into(),
                    "-rc_init_occupancy".into(),
                    "17825792".into(),
                    "-rc_max_vbv_use".into(),
                    "1".into(),
                    "-rc_min_vbv_use".into(),
                    "1".into(),
                    "-g".into(),
                    fmt.gop_size().to_string(),
                    "-bf".into(),
                    "2".into(),
                    "-sc_threshold".into(),
                    "1000000000".into(),
                    "-mpv_flags".into(),
                    "+strict_gop".into(),
                    "-flags".into(),
                    if fmt.is_interlaced() {
                        "+ilme+ildct+cgop".into()
                    } else {
                        "+cgop".into()
                    },
                ]);
                if fmt.is_interlaced() {
                    args.extend(["-alternate_scan".into(), "1".into()]);
                }
                args.extend([
                    "-intra_vlc".into(),
                    "1".into(),
                    "-non_linear_quant".into(),
                    "1".into(),
                    "-intra_dc_precision".into(),
                    "2".into(),
                    "-qmin".into(),
                    "1".into(),
                    "-qmax".into(),
                    "28".into(),
                    "-vf".into(),
                    vf,
                    "-r".into(),
                    fmt.frame_rate().into(),
                    "-map".into(),
                    "0:v:0".into(),
                    "-map".into(),
                    "0:a?".into(),
                    "-c:a".into(),
                    "pcm_s24le".into(),
                    "-ar".into(),
                    "48000".into(),
                    "-ac".into(),
                    options.xdcam_audio_channels.count().to_string(),
                    "-f".into(),
                    "mxf".into(),
                ]);
            }
            _ => unreachable!("non-broadcast preset routed to append_broadcast_preset_args"),
        }
    }

    fn append_specialized_preset_args(
        args: &mut Vec<String>,
        preset: ExportPreset,
        options: &PresetOptions,
        waveform_bg_input_idx: Option<usize>,
    ) {
        match preset {
            ExportPreset::StreamCopy => {
                args.extend([
                    "-map".into(),
                    "0".into(),
                    "-c".into(),
                    "copy".into(),
                    "-map".into(),
                    "-0:s?".into(),
                    "-copy_unknown".into(),
                ]);
            }
            ExportPreset::AudioOnly => {
                args.push("-vn".into());
                match options.audio_only_format {
                    AudioOnlyFormat::Wav => {
                        args.extend([
                            "-c:a".into(),
                            options.audio_only_wav_bit_depth.ffmpeg_codec().into(),
                            "-rf64".into(),
                            "auto".into(),
                        ]);
                    }
                    AudioOnlyFormat::Flac => {
                        args.extend(["-c:a".into(), "flac".into()]);
                    }
                    AudioOnlyFormat::Aac => {
                        args.extend([
                            "-c:a".into(),
                            "aac".into(),
                            "-b:a".into(),
                            options.effective_audio_only_bitrate().ffmpeg_value().into(),
                            "-movflags".into(),
                            "+faststart".into(),
                        ]);
                    }
                    AudioOnlyFormat::Mp4Aac => {
                        let codec = options.audio_only_mp4_codec;
                        args.extend(["-c:a".into(), codec.ffmpeg_codec().into()]);
                        if codec.requires_bitrate() {
                            args.extend([
                                "-b:a".into(),
                                options.effective_audio_only_bitrate().ffmpeg_value().into(),
                            ]);
                        }
                        args.extend(["-movflags".into(), "+faststart".into()]);
                    }
                    AudioOnlyFormat::Mp3 => {
                        args.extend([
                            "-c:a".into(),
                            "libmp3lame".into(),
                            "-b:a".into(),
                            options.effective_audio_only_bitrate().ffmpeg_value().into(),
                        ]);
                    }
                    AudioOnlyFormat::Opus => {
                        args.extend([
                            "-c:a".into(),
                            "libopus".into(),
                            "-b:a".into(),
                            options.effective_audio_only_bitrate().ffmpeg_value().into(),
                        ]);
                    }
                }
            }
            ExportPreset::AnimatedStill => {
                let anim = &options.animated_still;
                let max_dim = (anim.max_dimension > 0).then_some(anim.max_dimension);
                let fps_prefix = if anim.fps > 0 {
                    format!("fps={},", anim.fps.clamp(1, 60))
                } else {
                    String::new()
                };
                match options.animated_still_format {
                    AnimatedStillFormat::Avif => {
                        let crf = (63u32.saturating_sub((anim.quality.min(100) * 50) / 100))
                            .clamp(12, 55);
                        args.extend([
                            "-pix_fmt".into(),
                            "yuv420p10le".into(),
                            "-c:v".into(),
                            "libsvtav1".into(),
                            "-preset".into(),
                            "6".into(),
                            "-crf".into(),
                            crf.to_string(),
                            "-f".into(),
                            "avif".into(),
                            "-an".into(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                        ]);
                    }
                    AnimatedStillFormat::Gif => {
                        let gif_fps = if anim.fps > 0 {
                            anim.fps.clamp(1, 50)
                        } else {
                            15
                        };
                        let scale_chain = Self::desqueeze_filter(max_dim);
                        args.extend([
                            "-vf".into(),
                            format!(
                                "fps={gif_fps},{scale_chain},split[s0][s1];\
                                 [s0]palettegen=max_colors=256:stats_mode=diff[p];\
                                 [s1][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle"
                            ),
                            "-loop".into(),
                            anim.loop_count.to_string(),
                            "-an".into(),
                        ]);
                    }
                    AnimatedStillFormat::Apng => {
                        args.extend([
                            "-plays".into(),
                            anim.loop_count.to_string(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                            "-an".into(),
                        ]);
                    }
                    AnimatedStillFormat::Webp => {
                        args.extend([
                            "-c:v".into(),
                            "libwebp_anim".into(),
                            "-lossless".into(),
                            if anim.lossless { "1" } else { "0" }.into(),
                            "-q:v".into(),
                            anim.quality.min(100).to_string(),
                            "-loop".into(),
                            anim.loop_count.to_string(),
                            "-vf".into(),
                            format!("{fps_prefix}{}", Self::desqueeze_filter(max_dim)),
                            "-an".into(),
                        ]);
                    }
                }
            }
            ExportPreset::WaveformVideo => {
                let (w, h) = options.waveform_resolution.dimensions();
                let mode = options.waveform_style.ffmpeg_mode();
                let fps = options.waveform_fps.clamp(15, 60);
                let fg_hex = options
                    .waveform_custom_fg_hex
                    .as_deref()
                    .and_then(parse_hex_to_ffmpeg)
                    .unwrap_or_else(|| options.waveform_color.ffmpeg_hex().to_string());
                let bg_hex = options
                    .waveform_custom_bg_hex
                    .as_deref()
                    .and_then(parse_hex_to_ffmpeg)
                    .unwrap_or_else(|| "0x111216".to_string());
                let opacity = options.waveform_opacity.clamp(0.1, 1.0);
                let color_spec = if opacity < 0.999 {
                    format!("{fg_hex}@{opacity:.2}")
                } else {
                    fg_hex
                };
                let audio_pre = if options.waveform_normalize {
                    "dynaudnorm=f=150:g=15,"
                } else {
                    ""
                };
                let wave_h = ((h as f64) * 0.45).round() as u32;
                let graph = if options.waveform_transparent {
                    format!(
                        "color=c=black@0.0:s={w}x{h}:r={fps},format=rgba[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec},format=rgba[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuva444p10le[vout]"
                    )
                } else if let Some(bg_idx) = waveform_bg_input_idx {
                    format!(
                        "[{bg_idx}:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},fps={fps}[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec}[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[vout]"
                    )
                } else {
                    format!(
                        "color=c={bg_hex}:s={w}x{h}:r={fps}[bg];\
                         [0:a]{audio_pre}showwaves=s={w}x{wave_h}:mode={mode}:rate={fps}:colors={color_spec}[wave];\
                         [bg][wave]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[vout]"
                    )
                };
                args.extend([
                    "-filter_complex".into(),
                    graph,
                    "-map".into(),
                    "[vout]".into(),
                    "-map".into(),
                    "0:a:0".into(),
                ]);
                if options.waveform_transparent {
                    args.extend([
                        "-c:v".into(),
                        "prores_ks".into(),
                        "-profile:v".into(),
                        "4".into(),
                        "-pix_fmt".into(),
                        "yuva444p10le".into(),
                        "-c:a".into(),
                        "pcm_s24le".into(),
                    ]);
                } else {
                    args.extend([
                        "-c:v".into(),
                        "libx264".into(),
                        "-crf".into(),
                        "20".into(),
                        "-preset".into(),
                        options.speed.x26x_preset().into(),
                        "-pix_fmt".into(),
                        "yuv420p".into(),
                        "-c:a".into(),
                        "aac".into(),
                        "-b:a".into(),
                        options.audio_bitrate.ffmpeg_value().into(),
                        "-movflags".into(),
                        "+faststart".into(),
                    ]);
                }
            }
            ExportPreset::ImageSequence => {
                args.extend(["-map".into(), "0:v:0".into(), "-an".into()]);
                args.extend(
                    options
                        .image_sequence_format
                        .ffmpeg_codec_args_with_quality(options.image_sequence_jpeg_quality),
                );
            }
            ExportPreset::Dcp | ExportPreset::Imf => {
                // Full multi-asset SMPTE packages are built by `amc_media::cinema`
                args.extend(["-map".into(), "0:v:0".into(), "-c:v".into(), "libopenjpeg".into()]);
            }
            ExportPreset::Custom1
            | ExportPreset::Custom2
            | ExportPreset::Custom3
            | ExportPreset::Custom4
            | ExportPreset::Custom5
            | ExportPreset::Custom6
            | ExportPreset::Custom7
            | ExportPreset::Custom8
            | ExportPreset::Custom9
            | ExportPreset::Custom10 => {
                if let Some(idx) = preset.custom_slot_index()
                    && let Some(slot) = options.custom_slots.get(idx)
                {
                    args.extend(parse_shell_args(&slot.ffmpeg_args));
                }
            }
            _ => unreachable!("non-specialized preset routed to append_specialized_preset_args"),
        }
    }

    pub(super) fn append_tv_vf_and_fps(
        args: &mut Vec<String>,
        base_vf: String,
        mode: TvFramerateMode,
        is_hevc: bool,
    ) {
        match mode {
            TvFramerateMode::Source => {
                args.extend(["-vf".into(), base_vf]);
            }
            TvFramerateMode::P25 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "25".into()]);
            }
            TvFramerateMode::P50 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "50".into()]);
            }
            TvFramerateMode::I50 => {
                if is_hevc {
                    args.extend(["-x265-params".into(), "interlace=tff".into()]);
                } else {
                    args.extend(["-flags".into(), "+ilme+ildct".into()]);
                }
                args.extend([
                    "-r".into(),
                    "25".into(),
                    "-vf".into(),
                    format!("{base_vf},fps=50,tinterlace=interleave_top,fieldorder=tff"),
                ]);
            }
            TvFramerateMode::P2997 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "30000/1001".into()]);
            }
            TvFramerateMode::P5994 => {
                args.extend(["-vf".into(), base_vf, "-r".into(), "60000/1001".into()]);
            }
            TvFramerateMode::I5994 => {
                if is_hevc {
                    args.extend(["-x265-params".into(), "interlace=tff".into()]);
                } else {
                    args.extend(["-flags".into(), "+ilme+ildct".into()]);
                }
                args.extend([
                    "-r".into(),
                    "30000/1001".into(),
                    "-vf".into(),
                    format!("{base_vf},fps=60000/1001,tinterlace=interleave_top,fieldorder=tff"),
                ]);
            }
        }
    }
}
