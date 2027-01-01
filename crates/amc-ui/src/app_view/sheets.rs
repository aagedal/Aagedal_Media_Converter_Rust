use super::*;

impl ConverterAppView {
    pub(super) fn open_timecode_sheet(
        &mut self,
        item_id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_tc = self
            .find_item(item_id)
            .and_then(|it| {
                it.metadata_edits
                    .as_ref()
                    .and_then(|e| e.timecode_override.clone())
                    .or_else(|| it.metadata.as_ref().and_then(|m| m.timecode.clone()))
            })
            .unwrap_or_else(|| self.settings.default_manual_timecode.clone());
        self.context_menu = None;
        self.show_tools_menu = false;
        self.tc_sheet_error = None;
        self.active_sheet = Some(ActiveSheet::Timecode(item_id));
        self.syncing_output_input = true;
        self.tc_sheet_input.update(cx, |inp, cx| {
            inp.set_value(initial_tc, window, cx);
        });
        self.syncing_output_input = false;
        cx.notify();
    }

    pub(super) fn apply_tc_sheet_value(
        &mut self,
        item_id: QueueItemId,
        raw: String,
        cx: &mut Context<Self>,
    ) {
        let fps = self
            .find_item(item_id)
            .and_then(|it| it.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        // Sanitize non-timecode characters and auto-clamp out-of-range fields (Swift `TimecodeView.swift`).
        let cleaned: String = raw
            .chars()
            .filter(|c| c.is_ascii_digit() || matches!(c, ':' | ';'))
            .take(11)
            .collect();
        let clamped = sanitize_and_clamp_timecode(&cleaned, fps).unwrap_or(cleaned);
        match validate_timecode_with_fps(&clamped, fps) {
            Ok(()) => {
                self.tc_sheet_error = None;
                if let Some(it) = self.find_item_mut(item_id) {
                    let edits = it.metadata_edits.get_or_insert_with(MetadataEdits::default);
                    edits.timecode_mode = TimecodeMode::Manual;
                    edits.timecode_override = Some(clamped);
                }
                self.persist_last_session();
            }
            Err(err) => {
                self.tc_sheet_error = Some(err);
            }
        }
        cx.notify();
    }

    pub(super) fn step_tc_sheet(
        &mut self,
        item_id: QueueItemId,
        delta_frames: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fps = self
            .find_item(item_id)
            .and_then(|it| it.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64())
            .unwrap_or(25.0);
        let current = self.tc_sheet_input.read(cx).value().trim().to_string();
        let seed = if validate_timecode(&current) {
            current
        } else {
            "01:00:00:00".to_string()
        };
        if let Some(next_tc) = step_timecode(&seed, delta_frames, fps) {
            self.syncing_output_input = true;
            self.tc_sheet_input.update(cx, |inp, cx| {
                inp.set_value(next_tc.clone(), window, cx);
            });
            self.syncing_output_input = false;
            self.apply_tc_sheet_value(item_id, next_tc, cx);
        }
    }

    pub(super) fn open_package_metadata_for_item(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let eff = item.effective_preset(self.selected_preset);
        self.show_tools_menu = false;
        self.preset_override_target = None;
        match eff {
            ExportPreset::Dcp => self.open_dcp_metadata_sheet(id, window, cx),
            ExportPreset::Imf => self.open_imf_metadata_sheet(id, window, cx),
            _ => {}
        }
    }

    pub(super) fn open_dcp_metadata_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let resolved = self
            .settings
            .package_metadata
            .resolve_dcp_metadata(item.dcp_metadata.as_ref(), &item.source_path);
        self.dcp_draft_kind = resolved.content_kind;
        self.pkg_title_input.update(cx, |inp, cx| {
            inp.set_value(resolved.content_title, window, cx);
        });
        self.pkg_annotation_input.update(cx, |inp, cx| {
            inp.set_value(resolved.annotation, window, cx);
        });
        self.pkg_rating_input.update(cx, |inp, cx| {
            inp.set_value(resolved.rating_label, window, cx);
        });
        self.pkg_lang_input.update(cx, |inp, cx| {
            inp.set_value(resolved.audio_language, window, cx);
        });
        self.active_sheet = Some(ActiveSheet::DcpMetadata(id));
        cx.notify();
    }

    pub(super) fn save_dcp_metadata_sheet(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        let title = self.pkg_title_input.read(cx).value().trim().to_string();
        let annotation = self.pkg_annotation_input.read(cx).value().trim().to_string();
        let rating = self.pkg_rating_input.read(cx).value().trim().to_string();
        let lang_raw = self.pkg_lang_input.read(cx).value().trim().to_string();
        let audio_language = if lang_raw.is_empty() {
            "en".to_string()
        } else {
            lang_raw
        };
        let kind = self.dcp_draft_kind;
        if let Some(item) = self.find_item_mut(id) {
            item.dcp_metadata = Some(DcpItemMetadata {
                content_title: title,
                content_kind: kind,
                annotation,
                rating_label: rating,
                audio_language,
            });
        }
        self.settings.package_metadata.dcp_content_kind = kind.as_str().to_string();
        self.save_settings_safely();
    }

    pub(super) fn open_imf_metadata_sheet(
        &mut self,
        id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(id).cloned() else {
            return;
        };
        let resolved = self
            .settings
            .package_metadata
            .resolve_imf_metadata(item.imf_metadata.as_ref(), &item.source_path);
        self.imf_draft_kind = resolved.content_kind;
        self.pkg_title_input.update(cx, |inp, cx| {
            inp.set_value(resolved.content_title, window, cx);
        });
        self.pkg_annotation_input.update(cx, |inp, cx| {
            inp.set_value(resolved.annotation, window, cx);
        });
        self.pkg_lang_input.update(cx, |inp, cx| {
            inp.set_value(resolved.audio_language, window, cx);
        });
        self.active_sheet = Some(ActiveSheet::ImfMetadata(id));
        cx.notify();
    }

    pub(super) fn save_imf_metadata_sheet(&mut self, id: QueueItemId, cx: &mut Context<Self>) {
        let title = self.pkg_title_input.read(cx).value().trim().to_string();
        let annotation = self.pkg_annotation_input.read(cx).value().trim().to_string();
        let lang_raw = self.pkg_lang_input.read(cx).value().trim().to_string();
        let audio_language = if lang_raw.is_empty() {
            "en".to_string()
        } else {
            lang_raw
        };
        let kind = self.imf_draft_kind;
        if let Some(item) = self.find_item_mut(id) {
            item.imf_metadata = Some(ImfItemMetadata {
                content_title: title,
                content_kind: kind,
                annotation,
                audio_language,
            });
        }
        self.settings.package_metadata.imf_content_kind = kind.as_str().to_string();
        self.save_settings_safely();
    }

    pub(super) fn render_about_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let version = env!("CARGO_PKG_VERSION");

        let tool_badges: Vec<(&str, bool)> = vec![
            ("FFmpeg", self.binaries.ffmpeg.is_some()),
            ("FFprobe", self.binaries.ffprobe.is_some()),
            ("bmxtools", self.binaries.bmxtranswrap.is_some()),
            ("libmpv", self.mpv_preview.read(cx).is_available()),
            ("yt-dlp", self.binaries.yt_dlp.is_some()),
            ("yt-dlp-rs", self.binaries.yt_dlp_rs.is_some()),
            ("AVM (AV2)", self.binaries.avmenc.is_some()),
            ("Whisper", self.binaries.whisper.is_some()),
            ("Tesseract", self.binaries.tesseract.is_some()),
            ("rclone", self.binaries.rclone.is_some()),
        ];

        div()
            .id("about-modal-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.show_about_modal = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(520.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .when_some(crate::app_icon_render_image(), |el, logo| {
                                        el.child(
                                            img(logo)
                                                .w(px(48.0))
                                                .h(px(48.0))
                                                .rounded(design::radius::MD)
                                                .flex_shrink_0(),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_base()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(fg)
                                                    .child("Aagedal Media Converter"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "Version {version}  •  Rust + GPUI"
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new("about-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_about_modal = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Cross-platform broadcast & post-production FFmpeg frontend for Linux (Wayland/Vulkan) and macOS (Metal), ported from Aagedal Media Converter (Swift)."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(tool_badges.into_iter().map(|(name, ok)| {
                                let tint = if ok {
                                    design::chip::GREEN
                                } else {
                                    design::chip::NEUTRAL
                                };
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(design::radius::SM)
                                    .text_xs()
                                    .bg(tint.bg)
                                    .border(design::HAIRLINE)
                                    .border_color(tint.border)
                                    .text_color(if ok { Hsla::from(tint.fg) } else { muted })
                                    .child(format!("{name}: {}", if ok { "ok" } else { "—" }))
                            })),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .text_color(muted)
                            .child("Licensed under GPL-3.0-or-later.")
                            .child("Bundles FFmpeg, libmpv, BBC bmxtools, rclone, AOM AVM, ssimulacra2_rs, Tesseract OCR + Leptonica, whisper.cpp, Silero VAD, and GPUI. Auto-downloads yt-dlp & Deno at runtime. See LICENSE and THIRD_PARTY_LICENSES.md."),
                    )
                    // Collapsible Bundled Licenses viewer (Swift AboutView / BundledLicensesView parity)
                    .when(self.show_about_licenses, |el| {
                        const LICENSES: &[(&str, &str, &str)] = &[
                            (
                                "Aagedal Media Converter",
                                "GPL-3.0-or-later",
                                "Copyright © Truls Aagedal and contributors. Distributed under the GNU General Public License v3.0 or later. Full source code, LICENSE, and THIRD_PARTY_LICENSES.md are included with the repository and release bundles.",
                            ),
                            (
                                "FFmpeg & Codecs",
                                "GPL-3.0-or-later / LGPL-2.1+",
                                "FFmpeg is a trademark of Fabrice Bellard. Bundled FFmpeg 9.1 is built with --enable-gpl --enable-version3 (zero nonfree components), Aagedal LGPL-2.1+ patches, and static x264, x265, SVT-AV1, libaom, libvpx, VVenC, libjxl, libwebp, OpenJPEG, Opus, Vorbis, LAME, FLAC, Theora, libass, FreeType, HarfBuzz, FriBidi, libvmaf, and whisper.cpp.",
                            ),
                            (
                                "libmpv & libplacebo",
                                "GPL-2.0-or-later / LGPL-2.1+",
                                "mpv media player library (https://mpv.io, effective GPL-3.0-or-later when linked with GPLv3 FFmpeg) and libplacebo (LGPL-2.1-or-later) power frame rendering, JKL shuttle playback, and track selection via runtime libmpv FFI.",
                            ),
                            (
                                "GPUI / gpui-kit",
                                "Apache-2.0 / MIT",
                                "GPUI GPU-accelerated desktop UI framework (Zed Industries) and gpui-kit components render the cross-platform Linux (Wayland/Vulkan) and macOS (Metal) interface.",
                            ),
                            (
                                "BBC bmxtools",
                                "BSD-3-Clause",
                                "BBC Research & Development bmx (bmxtranswrap, raw2bmx, mxf2raw) with static libMXF, libMXF++, uriparser (BSD-3-Clause), and expat (MIT) provides SMPTE OP1a, RDD9, AS-11, OP-Atom, and DCP/IMF MXF wrapping & inspection.",
                            ),
                            (
                                "rclone",
                                "MIT",
                                "Bundled static rclone binary (https://rclone.org) provides encrypted and checksum-verified SFTP, FTP/FTPS, SMB, S3, WebDAV, and rclone remote delivery.",
                            ),
                            (
                                "AVM (AV2)",
                                "BSD-3-Clause-Clear",
                                "Alliance for Open Media AVM reference encoder/decoder (avmenc / avmdec) powers experimental AV2 video encoding with pure-Rust IVF & Matroska muxing.",
                            ),
                            (
                                "Tesseract & Leptonica",
                                "Apache-2.0 / BSD-2-Clause",
                                "Bundled Tesseract OCR (Apache-2.0), tessdata_fast eng.traineddata (Apache-2.0), and statically linked Leptonica (BSD-2-Clause) convert Blu-ray PGS (.sup) and DVD VOBSUB (.idx/.sub) bitmap subtitles into UTF-8 SRT files.",
                            ),
                            (
                                "SSIMULACRA2",
                                "BSD-2-Clause",
                                "Bundled ssimulacra2_rs (https://github.com/rust-av/ssimulacra2) provides sampled perceptual frame quality analytics alongside VMAF, XPSNR, SSIM, and PSNR.",
                            ),
                            (
                                "Whisper, Silero VAD & Candle",
                                "MIT / Apache-2.0",
                                "whisper.cpp (MIT, statically linked into FFmpeg af_whisper), bundled Silero VAD GGML model (MIT), and pure-Rust Candle wav2vec2 CTC forced alignment (MIT / Apache-2.0).",
                            ),
                            (
                                "yt-dlp & Deno (Auto-downloaded)",
                                "Unlicense / MIT",
                                "yt-dlp (Unlicense) and Deno JS Runtime (MIT) are automatically downloaded on demand into the user's local app data directory so web downloads stay up to date even in read-only AppImage/Flatpak packages.",
                            ),
                        ];
                        let sel = self.about_license_idx.min(LICENSES.len() - 1);
                        let (comp_name, comp_lic, comp_body) = LICENSES[sel];
                        el.child(
                            div()
                                .p_2p5()
                                .rounded(design::radius::MD)
                                .bg(design::surface::WELL)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(LICENSES.iter().enumerate().map(|(idx, (name, _, _))| {
                                            let b = Button::new(SharedString::from(format!(
                                                "about-lic-{idx}"
                                            )))
                                            .xsmall()
                                            .label(*name);
                                            let b = if idx == sel { b.primary() } else { b.ghost() };
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                this.about_license_idx = idx;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(format!("{comp_name} — {comp_lic}")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(comp_body),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("about-check-updates")
                                    .primary()
                                    .xsmall()
                                    .label("Check for Updates")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_about_modal = false;
                                        this.open_settings_tab(
                                            crate::settings_view::SettingsTab::Updates,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("about-licenses-toggle")
                                    .outline()
                                    .xsmall()
                                    .label(if self.show_about_licenses {
                                        "Hide Licenses"
                                    } else {
                                        "Licenses…"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_about_licenses = !this.show_about_licenses;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("about-open-repo")
                                    .outline()
                                    .xsmall()
                                    .label("GitHub ↗")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.open_url(
                                            "https://github.com/aagedal/aagedal-media-converter-rs",
                                        );
                                    })),
                            )
                            .child(
                                Button::new("about-open-home")
                                    .ghost()
                                    .xsmall()
                                    .label("Homepage ↗")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.open_url("https://mediaconverter.aagedal.me");
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `TimecodeView.swift`: per-item SMPTE start timecode modal sheet with
    /// Preserve Source / Manual Override / Disable modes, source TC copy, and drop-frame nudges.
    pub(super) fn render_timecode_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let source_tc = item
            .and_then(|i| i.metadata.as_ref())
            .and_then(|m| m.timecode.clone());
        let fps = item
            .and_then(|i| i.metadata.as_ref())
            .and_then(|m| m.primary_video())
            .and_then(|v| v.frame_rate.as_ref())
            .map(|r| r.as_f64());
        let current_mode = item
            .and_then(|i| i.metadata_edits.as_ref())
            .map(|e| e.effective_timecode_mode())
            .unwrap_or(TimecodeMode::PreserveSource);
        let tc_error = self.tc_sheet_error.clone();

        div()
            .id("tc-sheet-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    this.tc_sheet_error = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(460.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("Timecode Configuration"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(format!(
                                                "{file_name}{}",
                                                fps.map(|r| format!("  •  {r:.3} fps"))
                                                    .unwrap_or_default()
                                            )),
                                    ),
                            )
                            .child(
                                Button::new("tc-sheet-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        this.tc_sheet_error = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(design::divider_h())
                    // 3-way Mode selector
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .children(TimecodeMode::ALL.iter().copied().map(|mode| {
                                let is_sel = current_mode == mode;
                                let b = Button::new(SharedString::from(format!(
                                    "tc-mode-{mode:?}"
                                )))
                                .xsmall()
                                .label(mode.label());
                                let b = if is_sel { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, window, cx| {
                                    this.tc_sheet_error = None;
                                    let current_val =
                                        this.tc_sheet_input.read(cx).value().trim().to_string();
                                    let mut sync_val: Option<String> = None;
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        let edits = it
                                            .metadata_edits
                                            .get_or_insert_with(MetadataEdits::default);
                                        edits.timecode_mode = mode;
                                        if mode != TimecodeMode::Manual {
                                            edits.timecode_override = None;
                                        } else {
                                            let val = if validate_timecode(&current_val) {
                                                current_val
                                            } else {
                                                "01:00:00:00".to_string()
                                            };
                                            edits.timecode_override = Some(val.clone());
                                            sync_val = Some(val);
                                        }
                                    }
                                    if let Some(val) = sync_val {
                                        this.syncing_output_input = true;
                                        this.tc_sheet_input.update(cx, |inp, cx| {
                                            inp.set_value(val, window, cx);
                                        });
                                        this.syncing_output_input = false;
                                    }
                                    this.persist_last_session();
                                    cx.notify();
                                }))
                            })),
                    )
                    // Source Timecode readout + Copy into manual field
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::MD)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(match source_tc.as_deref() {
                                        Some(tc) => format!("Source Timecode: {tc}"),
                                        None => "Source Timecode: None detected".to_string(),
                                    }),
                            )
                            .when_some(source_tc.clone(), |row, src| {
                                row.child(
                                    Button::new("tc-copy-source")
                                        .ghost()
                                        .xsmall()
                                        .label("Copy to Manual")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let val = src.clone();
                                            this.syncing_output_input = true;
                                            this.tc_sheet_input.update(cx, |inp, cx| {
                                                inp.set_value(val.clone(), window, cx);
                                            });
                                            this.syncing_output_input = false;
                                            this.apply_tc_sheet_value(item_id, val, cx);
                                        })),
                                )
                            }),
                    )
                    // Manual input + drop-frame-aware nudge buttons
                    .when(current_mode == TimecodeMode::Manual, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .child(Input::new(&self.tc_sheet_input).small()),
                                        )
                                        .children(
                                            [(-10i64, "-10f"), (-1, "-1f"), (1, "+1f"), (10, "+10f")]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(idx, (delta, lbl))| {
                                                    Button::new(("tc-nudge", idx))
                                                        .outline()
                                                        .xsmall()
                                                        .label(lbl)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.step_tc_sheet(
                                                                    item_id, delta, window, cx,
                                                                );
                                                            },
                                                        ))
                                                }),
                                        ),
                                )
                                .when_some(tc_error, |col, err| {
                                    col.child(
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(design::radius::SM)
                                            .bg(design::banner::DANGER.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::banner::DANGER.border)
                                            .text_xs()
                                            .text_color(design::banner::DANGER.fg)
                                            .child(err),
                                    )
                                }),
                        )
                    })
                    .when(current_mode == TimecodeMode::Disable, |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Start timecode metadata and QuickTime tmcd tracks will be omitted from the exported file."),
                        )
                    }),
            )
    }

    pub(super) fn open_metadata_popover(
        &mut self,
        item_id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_item_id = Some(item_id);
        self.show_tools_menu = false;
        self.show_preset_drawer = false;
        self.context_menu = None;
        let (title, artist, comment, desc) = self
            .find_item(item_id)
            .map(|it| {
                let ed = it.metadata_edits.as_ref();
                let src = it.metadata.as_ref();
                let title = ed
                    .and_then(|e| e.title.clone())
                    .or_else(|| src.and_then(|m| m.title.clone()))
                    .unwrap_or_default();
                let artist = ed.and_then(|e| e.artist.clone()).unwrap_or_default();
                let comment = it
                    .comment
                    .clone()
                    .or_else(|| ed.and_then(|e| e.comment.clone()))
                    .or_else(|| src.and_then(|m| m.comment.clone()))
                    .unwrap_or_default();
                let desc = ed.and_then(|e| e.description.clone()).unwrap_or_default();
                (title, artist, comment, desc)
            })
            .unwrap_or_default();
        self.syncing_output_input = true;
        self.meta_title_input
            .update(cx, |i, cx| i.set_value(title, window, cx));
        self.meta_artist_input
            .update(cx, |i, cx| i.set_value(artist, window, cx));
        self.meta_comment_input
            .update(cx, |i, cx| i.set_value(comment, window, cx));
        self.meta_desc_input
            .update(cx, |i, cx| i.set_value(desc, window, cx));
        self.syncing_output_input = false;
        self.active_sheet = Some(ActiveSheet::MetadataPopover(item_id));
        cx.notify();
    }

    /// SwiftUI `MetadataEditorPopoverView`: tabbed per-item Comment / Description / Title / Artist
    /// editor with master Write toggle, per-field Write/Preserve toggle, Source URL display, and
    /// live Output Comment preview.
    pub(super) fn render_metadata_popover_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".into());
        let edits = item
            .and_then(|i| i.metadata_edits.clone())
            .unwrap_or_default();
        let write_master = edits.write_edited_metadata;
        let include_date = item.is_some_and(|i| i.include_date_tag);
        let source_url = item.and_then(|i| i.source_url.clone());
        let date_ymd = amc_core::format_utc_timestamp(now_utc_secs())
            .chars()
            .take(10)
            .collect::<String>();
        let raw_comment = item
            .and_then(|i| i.comment.as_deref())
            .or(edits.comment.as_deref());
        let live_comment_preview = self
            .settings
            .comment_settings
            .format_comment(raw_comment, include_date, &date_ymd)
            .unwrap_or_else(|| "(empty — preserves source unless explicitly cleared)".into());

        let active_tab = self.meta_popover_tab;
        let field_write_state = match active_tab {
            MetadataPopoverTab::Comment => edits.write_comment,
            MetadataPopoverTab::Description => edits.write_description,
            MetadataPopoverTab::Title => edits.write_title,
            MetadataPopoverTab::Artist => edits.write_artist,
        };
        let field_write_label = match field_write_state {
            None => "Field Policy: Auto (Write if non-empty)",
            Some(true) => "Field Policy: Always Write (Clears if empty)",
            Some(false) => "Field Policy: Preserve Source Tag",
        };

        div()
            .id("meta-popover-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_sheet = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(540.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .child("Metadata Tag Editor"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .truncate()
                                            .child(file_name),
                                    ),
                            )
                            .child({
                                let b = Button::new("mp-master-write").xsmall().label(
                                    if write_master {
                                        "Write Edited Tags: On"
                                    } else {
                                        "Write Edited Tags: Off"
                                    },
                                );
                                let b = if write_master { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        let e = it
                                            .metadata_edits
                                            .get_or_insert_with(MetadataEdits::default);
                                        e.write_edited_metadata = !e.write_edited_metadata;
                                    }
                                    cx.notify();
                                }))
                            }),
                    )
                    // Tab bar: Comment / Description / Title / Artist
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(MetadataPopoverTab::ALL.iter().copied().map(|tab| {
                                let active = tab == active_tab;
                                let b = Button::new(SharedString::from(format!("mp-tab-{tab:?}")))
                                    .xsmall()
                                    .label(tab.label());
                                let b = if active { b.primary() } else { b.ghost() };
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    this.meta_popover_tab = tab;
                                    cx.notify();
                                }))
                            })),
                    )
                    // Active field input + per-field policy toggle
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(match active_tab {
                                MetadataPopoverTab::Comment => {
                                    Input::new(&self.meta_comment_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Description => {
                                    Input::new(&self.meta_desc_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Title => {
                                    Input::new(&self.meta_title_input).small().into_any_element()
                                }
                                MetadataPopoverTab::Artist => {
                                    Input::new(&self.meta_artist_input).small().into_any_element()
                                }
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        Button::new("mp-field-policy")
                                            .outline()
                                            .xsmall()
                                            .label(field_write_label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    let e = it
                                                        .metadata_edits
                                                        .get_or_insert_with(MetadataEdits::default);
                                                    let slot = match active_tab {
                                                        MetadataPopoverTab::Comment => {
                                                            &mut e.write_comment
                                                        }
                                                        MetadataPopoverTab::Description => {
                                                            &mut e.write_description
                                                        }
                                                        MetadataPopoverTab::Title => {
                                                            &mut e.write_title
                                                        }
                                                        MetadataPopoverTab::Artist => {
                                                            &mut e.write_artist
                                                        }
                                                    };
                                                    *slot = match *slot {
                                                        None => Some(true),
                                                        Some(true) => Some(false),
                                                        Some(false) => None,
                                                    };
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .when(active_tab == MetadataPopoverTab::Comment, |row| {
                                        let b = Button::new("mp-date-tag").xsmall().label(
                                            if include_date {
                                                "Date Tag: On"
                                            } else {
                                                "Date Tag: Off"
                                            },
                                        );
                                        let b = if include_date { b.primary() } else { b.ghost() };
                                        row.child(b.on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(it) = this.find_item_mut(item_id) {
                                                it.include_date_tag = !it.include_date_tag;
                                            }
                                            cx.notify();
                                        })))
                                    }),
                            ),
                    )
                    // Live Output Comment preview box
                    .child(
                        div()
                            .p_2p5()
                            .rounded(design::radius::MD)
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Output Comment Preview (with prefix / date tag / suffix):"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x93c5fd))
                                    .child(live_comment_preview),
                            ),
                    )
                    .when_some(source_url, |el, url| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(format!("Source URL: {url}")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("mp-done")
                                    .primary()
                                    .small()
                                    .label("Done")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        this.persist_last_session();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `TrackPickerSheet` modal for picking an audio track (Whisper transcription) or
    /// bitmap subtitle track (PGS/VOBSUB OCR) on a specific queue item.
    pub(super) fn render_track_picker_sheet(
        &self,
        item_id: QueueItemId,
        mode: TrackPickerMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Selected Clip".to_string());
        let (title, message) = match mode {
            TrackPickerMode::WhisperAudio => (
                "Select Audio Track for Transcription",
                format!("Choose which audio stream in {file_name} Whisper should transcribe."),
            ),
            TrackPickerMode::BitmapOcr => (
                "Select Bitmap Subtitle Track for OCR",
                format!("Choose which PGS/VOBSUB track in {file_name} Tesseract should OCR to SRT."),
            ),
        };

        let mut rows: Vec<(Option<usize>, String, bool)> = Vec::new();
        if let Some(it) = item {
            match mode {
                TrackPickerMode::WhisperAudio => {
                    rows.push((
                        None,
                        "Default (First Audio Stream)".to_string(),
                        it.selected_audio_stream_index.is_none(),
                    ));
                    if let Some(meta) = &it.metadata {
                        for (idx, a) in meta.audio_streams.iter().enumerate() {
                            let mut parts = vec![format!("Track {}", idx + 1)];
                            if let Some(lang) = a.language.as_deref().filter(|s| !s.trim().is_empty()) {
                                parts.push(lang.to_uppercase());
                            }
                            if let Some(t) = a.title.as_deref().filter(|s| !s.trim().is_empty()) {
                                parts.push(t.to_string());
                            }
                            if let Some(ch) = a.channels {
                                parts.push(format!("{ch}ch"));
                            }
                            if let Some(codec) = a.codec.as_deref() {
                                parts.push(codec.to_string());
                            }
                            rows.push((
                                Some(idx),
                                parts.join(" · "),
                                it.selected_audio_stream_index == Some(idx),
                            ));
                        }
                    }
                }
                TrackPickerMode::BitmapOcr => {
                    if let Some(meta) = &it.metadata {
                        for (sub_idx, s) in meta.subtitle_streams.iter().enumerate() {
                            let Some(codec) = s.codec.as_deref() else {
                                continue;
                            };
                            if !is_bitmap_subtitle_codec(codec) {
                                continue;
                            }
                            let mut parts = vec![format!("Subtitle #{}", sub_idx + 1)];
                            if let Some(lang) = s.language.as_deref().filter(|l| !l.trim().is_empty()) {
                                parts.push(lang.to_uppercase());
                            }
                            if let Some(t) = s.title.as_deref().filter(|t| !t.trim().is_empty()) {
                                parts.push(t.to_string());
                            }
                            parts.push(codec.to_string());
                            rows.push((
                                Some(sub_idx),
                                parts.join(" · "),
                                it.selected_bitmap_subtitle_stream_index == Some(sub_idx),
                            ));
                        }
                    }
                }
            }
        }

        div()
            .id("track-picker-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_sheet = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(420.0))
                    .max_h(px(480.0))
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px_5()
                            .py_3()
                            .border_b(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(title),
                            )
                            .child(div().text_xs().text_color(muted).child(message)),
                    )
                    .child(
                        div()
                            .id("track-picker-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(rows.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p_3()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("No matching tracks detected on this clip."),
                                )
                            })
                            .children(rows.into_iter().enumerate().map(|(i, (idx_opt, label, selected))| {
                                let btn = Button::new(SharedString::from(format!("tp-row-{i}")))
                                    .small()
                                    .label(if selected {
                                        format!("✓  {label}")
                                    } else {
                                        label
                                    });
                                let btn = if selected { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(it) = this.find_item_mut(item_id) {
                                        match mode {
                                            TrackPickerMode::WhisperAudio => {
                                                it.selected_audio_stream_index = idx_opt;
                                                it.subtitle_method = SubtitleConversionMethod::Whisper;
                                                it.auto_transcribe = true;
                                            }
                                            TrackPickerMode::BitmapOcr => {
                                                it.selected_bitmap_subtitle_stream_index = idx_opt;
                                                it.subtitle_method = SubtitleConversionMethod::BitmapOcr;
                                                it.auto_transcribe = true;
                                            }
                                        }
                                    }
                                    this.active_sheet = None;
                                    this.persist_last_session();
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .px_4()
                            .py_2p5()
                            .border_t(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .justify_end()
                            .child(
                                Button::new("tp-cancel")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `VideoFileCellView` Error Details diagnostic modal with Copy Diagnostics button.
    pub(super) fn render_error_details_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item = self.find_item(item_id);
        let file_name = item
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Failed Item".to_string());
        let source_path = item
            .map(|i| i.source_path.display().to_string())
            .unwrap_or_default();
        let is_partial_download = item.is_some_and(|i| i.is_partial_download());
        // Aggregate errors across all stages (download/conversion, subtitle, upload, analytics) matching Swift `QueueFailureDiagnostics`.
        let mut stage_errors: Vec<String> = Vec::new();
        if let Some(it) = item {
            if let Some(err) = &it.error_message {
                let stage_tag = if it.download.as_ref().is_some_and(|d| !d.is_completed) {
                    "Download"
                } else {
                    "Conversion"
                };
                stage_errors.push(format!("[{stage_tag}] {err}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.subtitle_status {
                stage_errors.push(format!("[Subtitles] {msg}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.upload_status {
                stage_errors.push(format!("[Upload] {msg}"));
            }
            if let FollowUpStatus::Failed(msg) = &it.analytics_status {
                stage_errors.push(format!("[Analytics] {msg}"));
            }
        }
        let error_text = if stage_errors.is_empty() {
            "Unknown conversion error.".to_string()
        } else {
            stage_errors.join("\n\n")
        };
        let eff_preset = item
            .map(|i| i.effective_preset(self.selected_preset))
            .unwrap_or(self.selected_preset);
        let preset_name = eff_preset.resolved_display_name(&self.settings.preset_options);
        let redacted_error = redact_diagnostic_text(&error_text);
        let redacted_path = redact_diagnostic_text(&source_path);
        let diag_report = format!(
            "Aagedal Media Converter v{} ({}/{})\nFile: {file_name}\nPath: {redacted_path}\nPreset: {preset_name}\nErrors:\n{redacted_error}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let diag_copy = diag_report.clone();

        div()
            .id("err-details-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_sheet = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(560.0))
                    .max_h(px(480.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DANGER)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xfca5a5))
                                    .child(format!("Error Details — {file_name}")),
                            )
                            .child(
                                Button::new("err-details-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_sheet = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(is_partial_download, |el| {
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icon(AmcIcon::AlertTriangle, 14.0, rgb(0xfbbf24)))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child("A partial file was saved on disk before the download failed. You can inspect it with Show Partial / Drag Partial or retry."),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("err-details-scroll")
                            .flex_1()
                            .max_h(px(300.0))
                            .p_3()
                            .rounded(design::radius::MD)
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .overflow_y_scroll()
                            .text_xs()
                            .text_color(fg)
                            .child(diag_report),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Copy diagnostics to share in a bug report."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("err-details-copy")
                                            .outline()
                                            .xsmall()
                                            .label("Copy Diagnostics")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    diag_copy.clone(),
                                                ));
                                                this.status_notice =
                                                    Some("Copied error diagnostics to clipboard.".into());
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("err-details-reset")
                                            .primary()
                                            .xsmall()
                                            .label("Reset Item")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let clear_edits = this.settings.reset_clears_edits;
                                                if let Some(it) = this.find_item_mut(item_id) {
                                                    Self::reset_item_with_policy(it, clear_edits);
                                                }
                                                this.active_sheet = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
    }

    /// Swift `recursiveEncodingClicked` (row button): asks for 2–100 generations.
    pub(super) fn open_recursive_encoding_prompt(
        &mut self,
        item_id: QueueItemId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.find_item(item_id) else {
            return;
        };
        if item.status == ConversionStatus::Converting {
            return;
        }
        let current = item.recursive_generations.unwrap_or(10);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current.to_string()));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_recursive_encoding_prompt(window, cx);
            }
        });
        input.update(cx, |inp, cx| inp.focus(window, cx));
        self.context_menu = None;
        self.show_tools_menu = false;
        self.recursive_prompt = Some(RecursiveEncodingPrompt {
            item_id,
            input,
            invalid: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Saves the prompt's value, or keeps it open with Swift's hint when the
    /// value isn't a whole number from 2 to 100.
    pub(super) fn save_recursive_encoding_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.recursive_prompt.as_mut() else {
            return;
        };
        let raw = prompt.input.read(cx).value().to_string();
        let Some(count) = parse_recursive_generations(&raw) else {
            prompt.invalid = true;
            cx.notify();
            return;
        };
        let item_id = prompt.item_id;
        if let Some(item) = self.find_item_mut(item_id)
            && item.status != ConversionStatus::Converting
        {
            item.recursive_generations = Some(count);
            self.persist_last_session();
        }
        self.close_recursive_encoding_prompt(window, cx);
    }

    pub(super) fn close_recursive_encoding_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recursive_prompt = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn render_recursive_encoding_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let Some(prompt) = self.recursive_prompt.as_ref() else {
            return div().into_any_element();
        };
        let body = if prompt.invalid {
            "Enter a whole number from 2 to 100. Each generation encodes the previous output, and all generations are saved."
        } else {
            "Each generation encodes the previous output using the selected preset. All generations are saved in a separate folder. Choose 2–100 total generations."
        };
        div()
            .id("recursive-prompt-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_recursive_encoding_prompt(window, cx);
                }),
            )
            .child(
                div()
                    .w(px(380.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg)
                            .child("Recursive Encoding"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if prompt.invalid {
                                Hsla::from(rgb(0xfca5a5))
                            } else {
                                muted
                            })
                            .child(body),
                    )
                    .child(Input::new(&prompt.input).small())
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("recursive-prompt-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_recursive_encoding_prompt(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("recursive-prompt-save")
                                    .primary()
                                    .xsmall()
                                    .label("Save")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_recursive_encoding_prompt(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// SwiftUI confirmation modal for destructive queue actions (Clear Queue, Delete Group).
    pub(super) fn render_confirm_modal(
        &self,
        action: ConfirmAction,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let (title, body, confirm_label) = match action {
            ConfirmAction::ClearQueue => (
                "Clear Queue?".to_string(),
                format!(
                    "Remove all {} clip(s) and {} group(s) from the encoding queue? Source files on disk will not be deleted.",
                    self.items.len(),
                    self.groups.len()
                ),
                "Clear All",
            ),
            ConfirmAction::DeleteGroup(gid) => {
                let grp = self.groups.iter().find(|g| g.id == gid);
                let name = grp.map(|g| g.name.as_str()).unwrap_or("Group");
                let count = grp.map(|g| g.items.len()).unwrap_or(0);
                (
                    format!("Delete Group \"{name}\"?"),
                    format!(
                        "Remove this encoding group and its {count} clip(s) from the queue? Use Ungroup instead to keep clips in the queue."
                    ),
                    "Delete Group",
                )
            }
            // Swift `AppDelegate.confirmQuitWhileEncoding`.
            ConfirmAction::QuitWhileEncoding => {
                let running = self.running_encode_count(cx);
                (
                    if running == 1 {
                        "1 encode is still running".to_string()
                    } else {
                        format!("{running} encodes are still running")
                    },
                    "Quitting stops the encode. Unfinished items can be restored from Last Session the next time you open the app.".to_string(),
                    "Quit",
                )
            }
        };
        let dont_ask = self.quit_dont_ask_again;

        div()
            .id("confirm-modal-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.confirm_action = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(420.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg)
                            .child(title),
                    )
                    .child(div().text_xs().text_color(muted).child(body))
                    .when(action == ConfirmAction::QuitWhileEncoding, |el| {
                        el.child(
                            div()
                                .id("quit-dont-ask-again")
                                .flex()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.quit_dont_ask_again = !this.quit_dont_ask_again;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded(px(4.0))
                                        .bg(if dont_ask {
                                            rgb(0x2563eb)
                                        } else {
                                            design::surface::WELL
                                        })
                                        .border(design::HAIRLINE)
                                        .border_color(if dont_ask {
                                            rgb(0x60a5fa)
                                        } else {
                                            design::ring::STRONG
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(dont_ask, |el| {
                                            el.child(icon(AmcIcon::Check, 10.0, rgb(0xffffff)))
                                        }),
                                )
                                .child(div().text_xs().text_color(fg).child("Don’t ask again")),
                        )
                    })
                    .child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("confirm-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_action = None;
                                        cx.notify();
                                    })),
                            )
                            .when_some(
                                match action {
                                    ConfirmAction::DeleteGroup(gid) => Some(gid),
                                    _ => None,
                                },
                                |row, gid| {
                                    row.child(
                                        Button::new("confirm-ungroup-instead")
                                            .outline()
                                            .xsmall()
                                            .label("Ungroup Instead")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_action = None;
                                                if let Some(pos) =
                                                    this.groups.iter().position(|g| g.id == gid)
                                                {
                                                    if this.groups[pos].effective_status()
                                                        == ConversionStatus::Converting
                                                    {
                                                        this.status_notice = Some(
                                                            "Cannot ungroup while encoding is active."
                                                                .into(),
                                                        );
                                                        cx.notify();
                                                        return;
                                                    }
                                                    this.push_queue_undo_snapshot();
                                                    let grp = this.groups.remove(pos);
                                                    let was_seq = grp.sequential_naming_enabled;
                                                    if this.selected_group_id == Some(gid) {
                                                        this.selected_group_id = None;
                                                    }
                                                    for mut item in grp.items {
                                                        if was_seq {
                                                            item.custom_output_stem = None;
                                                        }
                                                        this.items.push(item);
                                                    }
                                                    this.persist_last_session();
                                                }
                                                cx.notify();
                                            })),
                                    )
                                },
                            )
                            .child(
                                Button::new("confirm-proceed")
                                    .danger()
                                    .xsmall()
                                    .label(confirm_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.confirm_action = None;
                                        match action {
                                            ConfirmAction::ClearQueue => {
                                                this.clear_queue_confirmed(window, cx);
                                            }
                                            ConfirmAction::DeleteGroup(gid) => {
                                                this.delete_group_confirmed(gid, window, cx);
                                            }
                                            ConfirmAction::QuitWhileEncoding => {
                                                if this.quit_dont_ask_again {
                                                    this.settings.confirm_quit_while_encoding =
                                                        false;
                                                    this.save_settings_safely();
                                                }
                                                this.cancel_and_quit(cx);
                                            }
                                        }
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `DCPMetadataView.swift`: per-item DCP CPL/PKL metadata modal sheet.
    pub(super) fn render_dcp_metadata_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_name = self
            .find_item(item_id)
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Clip".to_string());

        div()
            .id("dcp-metadata-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.save_dcp_metadata_sheet(item_id, cx);
                    this.active_sheet = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(620.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("DCP Metadata"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(item_name),
                                    ),
                            )
                            .child(
                                Button::new("dcp-meta-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_dcp_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Content Title"))
                            .child(Input::new(&self.pkg_title_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("Content Kind"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(DcpContentKind::ALL.iter().copied().enumerate().map(
                                        |(i, kind)| {
                                            let active = self.dcp_draft_kind == kind;
                                            let btn = Button::new(("dcp-kind", i))
                                                .xsmall()
                                                .label(kind.display_name());
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.dcp_draft_kind = kind;
                                                cx.notify();
                                            }))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Rating (e.g. PG-13)"))
                                    .child(Input::new(&self.pkg_rating_input).small()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Audio Language (RFC 5646)"))
                                    .child(Input::new(&self.pkg_lang_input).small()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Annotation"))
                            .child(Input::new(&self.pkg_annotation_input).small()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("These fields are embedded in the DCP's Composition Playlist (CPL) and Packing List (PKL)."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("dcp-meta-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to Defaults")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(it) = this.find_item_mut(item_id) {
                                            it.dcp_metadata = None;
                                        }
                                        this.open_dcp_metadata_sheet(item_id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("dcp-meta-save")
                                    .primary()
                                    .small()
                                    .label("Save DCP Metadata")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_dcp_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.status_notice = Some("Saved DCP package metadata.".into());
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// SwiftUI `IMFMetadataView.swift`: per-item IMF CPL/PKL metadata modal sheet.
    pub(super) fn render_imf_metadata_sheet(
        &self,
        item_id: QueueItemId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let item_name = self
            .find_item(item_id)
            .map(|i| i.file_name())
            .unwrap_or_else(|| "Clip".to_string());

        div()
            .id("imf-metadata-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(design::surface::SCRIM)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.save_imf_metadata_sheet(item_id, cx);
                    this.active_sheet = None;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(600.0))
                    .p_5()
                    .rounded(design::radius::XL)
                    .bg(design::surface::POPOVER)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::STRONG)
                    .shadow(design::shadow::modal())
                    .flex()
                    .flex_col()
                    .gap_4()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(fg)
                                            .child("IMF Metadata"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(item_name),
                                    ),
                            )
                            .child(
                                Button::new("imf-meta-close")
                                    .ghost()
                                    .xsmall()
                                    .label("Done")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_imf_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("Content Title"))
                            .child(Input::new(&self.pkg_title_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("Content Kind"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(ImfContentKind::ALL.iter().copied().enumerate().map(
                                        |(i, kind)| {
                                            let active = self.imf_draft_kind == kind;
                                            let btn = Button::new(("imf-kind", i))
                                                .xsmall()
                                                .label(kind.display_name());
                                            let btn = if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.imf_draft_kind = kind;
                                                cx.notify();
                                            }))
                                        },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(200.0))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Audio Language (RFC 5646)"))
                                    .child(Input::new(&self.pkg_lang_input).small()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_xs().text_color(muted).child("Annotation"))
                                    .child(Input::new(&self.pkg_annotation_input).small()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("These fields are embedded in the SMPTE ST 2067-3 Composition Playlist (CPL) and Packing List (PKL)."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("imf-meta-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to Defaults")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(it) = this.find_item_mut(item_id) {
                                            it.imf_metadata = None;
                                        }
                                        this.open_imf_metadata_sheet(item_id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("imf-meta-save")
                                    .primary()
                                    .small()
                                    .label("Save IMF Metadata")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_imf_metadata_sheet(item_id, cx);
                                        this.active_sheet = None;
                                        this.status_notice = Some("Saved IMF package metadata.".into());
                                        this.focus_handle.focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

}

/// Swift's recursive encoding prompt (queue row button).
pub(super) struct RecursiveEncodingPrompt {
    pub(super) item_id: QueueItemId,
    pub(super) input: Entity<InputState>,
    /// Shows Swift's "Enter a whole number from 2 to 100" hint.
    pub(super) invalid: bool,
    pub(super) _subscription: Subscription,
}

/// A whole number of recursive generations from 2 to 100 (Swift's prompt).
pub(super) fn parse_recursive_generations(raw: &str) -> Option<u32> {
    raw.trim().parse::<u32>().ok().filter(|n| (2..=100).contains(n))
}
