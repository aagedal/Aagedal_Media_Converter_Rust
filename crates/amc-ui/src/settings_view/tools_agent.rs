use super::*;

impl SettingsView {
    pub(super) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_check_running {
            return;
        }
        self.update_check_running = true;
        self.update_check_result = None;
        cx.notify();
        let current = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { check_latest_github_release(&current) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.update_check_running = false;
                if res.is_ok() {
                    view.settings.last_update_check_utc = Some(amc_core::now_utc_secs());
                    view.commit(cx);
                }
                view.update_check_result = Some(res);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        let settings_snap = self.settings.clone();
        cx.spawn(async move |this, cx| {
            let (
                versions,
                tool_diags,
                model_diags,
                cache_bytes,
                cap_caps,
                w2v_model,
                silero_kb,
                tess_langs,
                temp_free_bytes,
                whisper_models,
            ) = cx
                .background_executor()
                .spawn(async move {
                    let ffmpeg_caps = bins
                        .ffmpeg
                        .as_deref()
                        .map(probe_ffmpeg_capabilities)
                        .unwrap_or_default();
                    let ffmpeg_whisper_ok = ffmpeg_caps.whisper_filter
                        || bins
                            .ffmpeg
                            .as_deref()
                            .is_some_and(ffmpeg_supports_whisper);
                    let ffmpeg_vmaf_ok = ffmpeg_caps.libvmaf
                        || bins
                            .ffmpeg
                            .as_deref()
                            .is_some_and(|ff| ffmpeg_supports_filter(ff, "libvmaf"));
                    let tool_diags = run_tool_diagnostics(&bins);
                    let model_diags = run_model_diagnostics(&settings_snap, &bins);
                    let cache_bytes = amc_media::measure_preview_cache_bytes();
                    let cap_caps = CaptureCapabilities::discover(&bins);
                    let w2v_model =
                        find_local_wav2vec2_model(settings_snap.wav2vec2_model_dir.as_deref());
                    let silero_kb = bins
                        .silero_vad
                        .as_ref()
                        .and_then(|p| std::fs::metadata(p).ok())
                        .map(|m| m.len() / 1024);
                    let tess_langs: Vec<String> = bins
                        .tesseract
                        .as_deref()
                        .map(list_tesseract_languages)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|code| !is_non_text_tesseract_model(code))
                        .collect();
                    let diag_detail = |id: &str| -> Option<String> {
                        tool_diags
                            .iter()
                            .find(|d| d.id == id)
                            .and_then(|d| {
                                d.version
                                    .clone()
                                    .or_else(|| d.note.clone())
                                    .or_else(|| d.failure.clone())
                            })
                    };
                    let versions = ToolVersions {
                        ffmpeg: diag_detail("ffmpeg"),
                        ffprobe: diag_detail("ffprobe"),
                        raw2bmx: diag_detail("raw2bmx"),
                        bmxtranswrap: diag_detail("bmxtranswrap"),
                        mxf2raw: diag_detail("mxf2raw"),
                        ytdlp: diag_detail("yt-dlp"),
                        ytdlp_rs: diag_detail("yt-dlp-rs"),
                        deno: diag_detail("deno"),
                        mpv: diag_detail("mpv"),
                        whisper: bins
                            .whisper
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "--version"))
                            .or_else(|| diag_detail("whisper")),
                        rclone: diag_detail("rclone"),
                        tesseract: diag_detail("tesseract"),
                        avmenc: diag_detail("avmenc"),
                        avmdec: diag_detail("avmdec"),
                        ssimulacra2: diag_detail("ssimulacra2"),
                        ffmpeg_whisper_ok,
                        ffmpeg_vmaf_ok,
                        ffmpeg_caps,
                    };
                    let temp_free_bytes = available_disk_bytes(&std::env::temp_dir());
                    let whisper_models = list_installed_whisper_models();
                    (
                        versions,
                        tool_diags,
                        model_diags,
                        cache_bytes,
                        cap_caps,
                        w2v_model,
                        silero_kb,
                        tess_langs,
                        temp_free_bytes,
                        whisper_models,
                    )
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.versions = versions;
                view.tool_diagnostics = tool_diags;
                view.model_diagnostics = model_diags;
                view.cached_preview_cache_bytes = cache_bytes;
                view.cached_capture_caps = Some(cap_caps);
                view.cached_w2v_model = w2v_model;
                view.cached_silero_size_kb = silero_kb;
                view.cached_tesseract_langs = tess_langs;
                view.cached_temp_free_bytes = temp_free_bytes;
                view.whisper_models = whisper_models;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_managed_tool_download(&mut self, tool: ManagedTool, cx: &mut Context<Self>) {
        if self.tool_dl_active.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tool_dl_active = Some(tool);
        self.tool_dl_status = Some(format!("Downloading {}…", tool.display_name()));
        self.tool_dl_cancel = Some(Arc::clone(&cancel));
        self.tool_dl_error = None;
        cx.notify();

        enum ManagedToolMsg {
            Stage(String),
            Done(Result<amc_media::ManagedToolInstallResult, String>),
        }

        let (tx, rx) = std::sync::mpsc::channel::<ManagedToolMsg>();
        let tx_bg = tx.clone();
        cx.background_executor()
            .spawn(async move {
                let res = download_managed_tool(tool, cancel, |prog| {
                    let pct = (prog.fraction * 100.0).round() as u32;
                    let _ = tx_bg.send(ManagedToolMsg::Stage(format!("{} ({pct}%)", prog.stage)));
                })
                .map_err(|e| e.to_string());
                let _ = tx_bg.send(ManagedToolMsg::Done(res));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            loop {
                let mut finished = false;
                loop {
                    match rx.try_recv() {
                        Ok(ManagedToolMsg::Stage(stage)) => {
                            if this
                                .update(cx, |view, cx| {
                                    view.tool_dl_status = Some(stage);
                                    cx.notify();
                                })
                                .is_err()
                            {
                                finished = true;
                                break;
                            }
                        }
                        Ok(ManagedToolMsg::Done(res)) => {
                            let _ = this.update(cx, |view, cx| {
                                view.tool_dl_active = None;
                                view.tool_dl_cancel = None;
                                match res {
                                    Ok(installed) => {
                                        let ver_suffix = installed
                                            .version
                                            .as_deref()
                                            .map(|v| format!(" ({v})"))
                                            .unwrap_or_default();
                                        view.tool_dl_status = Some(format!(
                                            "Installed {}{ver_suffix} to {}",
                                            installed.tool.display_name(),
                                            installed.path.display()
                                        ));
                                        view.tool_dl_error = None;
                                        view.binaries =
                                            MediaBinaries::discover_from_settings(&view.settings);
                                        cx.emit(SettingsEvent::RedetectBinaries);
                                        view.refresh_versions(cx);
                                    }
                                    Err(err) => {
                                        view.tool_dl_status = None;
                                        view.tool_dl_error = Some(err);
                                    }
                                }
                                cx.notify();
                            });
                            finished = true;
                            break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |view, cx| {
                                view.tool_dl_active = None;
                                view.tool_dl_cancel = None;
                                view.tool_dl_status = None;
                                view.tool_dl_error = Some("Tool download stopped unexpectedly.".into());
                                cx.notify();
                            });
                            finished = true;
                            break;
                        }
                    }
                }
                if finished || this.upgrade().is_none() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(120)).await;
            }
        })
        .detach();
    }

    pub(super) fn run_mcp_self_test(&mut self, cx: &mut Context<Self>) {
        let Some(bin) = self.binaries.mcp_server.clone() else {
            self.mcp_test_report = Some(McpSelfTestReport {
                ok: false,
                binary_path: PathBuf::from("aagedal-media-converter-mcp"),
                protocol_version: None,
                server_version: None,
                tool_count: 0,
                latency_ms: 0,
                message: "aagedal-media-converter-mcp binary was not found. Build with `cargo build --release -p amc-mcp` or set AMC_MCP_PATH.".into(),
            });
            cx.notify();
            return;
        };
        if self.mcp_test_running {
            return;
        }
        self.mcp_test_running = true;
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let report = probe_mcp_server(&bin);
            let _ = tx.send(report);
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(25))
                    .await;
                match rx.try_recv() {
                    Ok(report) => {
                        let _ = this.update(cx, |view, cx| {
                            view.mcp_test_running = false;
                            view.mcp_test_report = Some(report);
                            cx.notify();
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |view, cx| {
                            view.mcp_test_running = false;
                            view.settings_notice = Some(
                                "MCP self-test worker terminated unexpectedly.".to_string(),
                            );
                            cx.notify();
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        })
        .detach();
    }

    pub(super) fn render_agent_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let mono_font = cx.theme().mono_font_family.clone();

        let mcp_path = self
            .binaries
            .mcp_server
            .clone()
            .unwrap_or_else(|| PathBuf::from("aagedal-media-converter-mcp"));
        let mcp_found = self.binaries.mcp_server.is_some();
        let selected_client = self.selected_mcp_client;
        let config_snippet = selected_client.generate_config(&mcp_path);

        let status_card = self.section_box(
            "Local MCP Server (AI Agent Integration)",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Expose Aagedal Media Converter's 42 media automation tools (probing, planning, async batch jobs, analytics, transcription, subtitle embedding, MXF/DCP/IMF, and downloads) to local MCP clients over JSON-RPC stdio."),
                )
                .child(
                    div()
                        .p_2()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if mcp_found {
                                            rgb(0x86efac)
                                        } else {
                                            rgb(0xfde047)
                                        })
                                        .child(if mcp_found {
                                            "MCP Helper Binary Detected"
                                        } else {
                                            "MCP Helper Binary Not Found (using PATH fallback)"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono_font.clone())
                                        .text_color(fg)
                                        .truncate()
                                        .child(mcp_path.display().to_string()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let p = mcp_path.display().to_string();
                                    Button::new("s-mcp-copy-path")
                                        .ghost()
                                        .xsmall()
                                        .label("Copy Path")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                p.clone(),
                                            ));
                                            this.settings_notice =
                                                Some("Copied MCP server path to clipboard.".into());
                                            cx.notify();
                                        }))
                                })
                                .when(mcp_found, |el| {
                                    let reveal_path = mcp_path.clone();
                                    el.child(
                                        Button::new("s-mcp-reveal-helper")
                                            .ghost()
                                            .xsmall()
                                            .label("Reveal Helper")
                                            .on_click(move |_, _, _| {
                                                crate::reveal_path_on_disk(&reveal_path);
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("s-mcp-test")
                                        .primary()
                                        .xsmall()
                                        .disabled(self.mcp_test_running)
                                        .label(if self.mcp_test_running {
                                            "Testing..."
                                        } else {
                                            "Test MCP Server"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.run_mcp_self_test(cx);
                                        })),
                                ),
                        ),
                )
                .when_some(self.mcp_test_report.clone(), |el, rep| {
                    let tint = if rep.ok {
                        design::banner::SUCCESS
                    } else {
                        design::banner::DANGER
                    };
                    el.child(
                        div()
                            .p_2()
                            .rounded(design::radius::SM)
                            .bg(tint.bg)
                            .border(design::HAIRLINE)
                            .border_color(tint.border)
                            .text_xs()
                            .text_color(tint.fg)
                            .child(rep.message),
                    )
                })
                .into_any_element(),
            cx,
        );

        let snippet_for_copy = config_snippet.clone();
        let config_card = self.section_box(
            "MCP Client Setup Snippets",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(McpClientKind::ALL.iter().copied().enumerate().map(|(i, c)| {
                            let active = selected_client == c;
                            let b = Button::new(("s-mcp-client", i))
                                .xsmall()
                                .label(c.label());
                            let b = if active { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_mcp_client = c;
                                cx.notify();
                            }))
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(selected_client.config_hint()),
                )
                .child(
                    div()
                        .p_3()
                        .rounded(design::radius::SM)
                        .bg(design::surface::WELL)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .shadow(design::shadow::well_inset())
                        .font_family(mono_font.clone())
                        .text_xs()
                        .text_color(rgb(0xdbeafe))
                        .child(config_snippet),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("s-mcp-copy-config")
                                .primary()
                                .xsmall()
                                .label("Copy Configuration")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        snippet_for_copy.clone(),
                                    ));
                                    this.settings_notice = Some(format!(
                                        "Copied {} MCP configuration to clipboard.",
                                        selected_client.label()
                                    ));
                                    cx.notify();
                                })),
                        )
                        .when_some(self.settings_notice.clone(), |el, note| {
                            el.child(div().text_xs().text_color(rgb(0x86efac)).child(note))
                        }),
                )
                .into_any_element(),
            cx,
        );

        let access_card = self.section_box(
            "Agent Access Policy & Approved Source Folders",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.pill_row(
                    "Local MCP Access",
                    vec![{
                        let on = self.settings.mcp_enabled;
                        let b = Button::new("s-mcp-enabled").xsmall().label(if on {
                            "MCP Access: Enabled"
                        } else {
                            "MCP Access: Disabled"
                        });
                        let b = if on { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.mcp_enabled = !this.settings.mcp_enabled;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }],
                    cx,
                ))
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
                                .child(if self.settings.mcp_approved_folders.is_empty() {
                                    "Approved Source Folders: none. Agents can't read or convert any files until you add a folder."
                                } else {
                                    "Approved Source Folders (agents may only read media inside these directories):"
                                }),
                        )
                        .child(
                            Button::new("s-mcp-add-folder")
                                .outline()
                                .xsmall()
                                .label("+ Add Folder…")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.spawn(async move |entity, cx| {
                                        let picked = cx
                                            .background_executor()
                                            .spawn(async move {
                                                rfd::FileDialog::new()
                                                    .set_title("Approve Source Folder for MCP Agents")
                                                    .pick_folder()
                                            })
                                            .await;
                                        if let Some(dir) = picked {
                                            let _ = entity.update(cx, |v, cx| {
                                                if !v.settings.mcp_approved_folders.contains(&dir) {
                                                    v.settings.mcp_approved_folders.push(dir);
                                                    v.commit(cx);
                                                }
                                            });
                                        }
                                    })
                                    .detach();
                                })),
                        ),
                )
                .children(self.settings.mcp_approved_folders.iter().enumerate().map(|(idx, dir)| {
                    let path_str = dir.display().to_string();
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded(design::radius::SM)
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
                                .font_family(mono_font.clone())
                                .text_color(fg)
                                .truncate()
                                .child(path_str),
                        )
                        .child(
                            Button::new(("s-mcp-rm-dir", idx))
                                .ghost()
                                .xsmall()
                                .label("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if idx < this.settings.mcp_approved_folders.len() {
                                        this.settings.mcp_approved_folders.remove(idx);
                                        this.commit(cx);
                                    }
                                })),
                        )
                }))
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(status_card)
            .child(access_card)
            .child(config_card)
            .into_any_element()
    }

    pub(super) fn render_tools_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        struct ToolRow {
            id: &'static str,
            name: &'static str,
            path: Option<String>,
            version: Option<String>,
            override_target: Option<BinaryOverrideTarget>,
            is_overridden: bool,
        }

        let whisper_status_path = self
            .binaries
            .whisper
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| {
                self.versions
                    .ffmpeg_whisper_ok
                    .then(|| "Built-in FFmpeg af_whisper filter (bundled)".to_string())
            });

        let rows: Vec<ToolRow> = vec![
            ToolRow {
                id: "ffmpeg",
                name: "ffmpeg",
                path: self
                    .binaries
                    .ffmpeg
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ffmpeg.clone(),
                override_target: Some(BinaryOverrideTarget::Ffmpeg),
                is_overridden: self.settings.ffmpeg_path_override.is_some(),
            },
            ToolRow {
                id: "ffprobe",
                name: "ffprobe",
                path: self
                    .binaries
                    .ffprobe
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ffprobe.clone(),
                override_target: Some(BinaryOverrideTarget::Ffprobe),
                is_overridden: self.settings.ffprobe_path_override.is_some(),
            },
            ToolRow {
                id: "raw2bmx",
                name: "raw2bmx (bmxtools)",
                path: self
                    .binaries
                    .raw2bmx
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.raw2bmx.clone(),
                override_target: Some(BinaryOverrideTarget::Raw2bmx),
                is_overridden: self.settings.raw2bmx_path_override.is_some(),
            },
            ToolRow {
                id: "bmxtranswrap",
                name: "bmxtranswrap (bmxtools)",
                path: self
                    .binaries
                    .bmxtranswrap
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.bmxtranswrap.clone(),
                override_target: Some(BinaryOverrideTarget::Bmxtranswrap),
                is_overridden: self.settings.bmxtranswrap_path_override.is_some(),
            },
            ToolRow {
                id: "mxf2raw",
                name: "mxf2raw (bmxtools)",
                path: self
                    .binaries
                    .mxf2raw
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.mxf2raw.clone(),
                override_target: Some(BinaryOverrideTarget::Mxf2raw),
                is_overridden: self.settings.mxf2raw_path_override.is_some(),
            },
            ToolRow {
                id: "libmpv",
                name: "libmpv (embedded preview)",
                path: if self.libmpv_ok {
                    #[cfg(target_os = "macos")]
                    let detail = "Loaded via runtime FFI (Metal/MoltenVK EDR + SW fallback)";
                    #[cfg(not(target_os = "macos"))]
                    let detail = "Loaded via runtime FFI (MPV_RENDER_API_TYPE_SW)";
                    Some(detail.to_string())
                } else {
                    None
                },
                version: None,
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "mpv",
                name: "mpv CLI",
                path: self.binaries.mpv.as_ref().map(|p| p.display().to_string()),
                version: self.versions.mpv.clone(),
                override_target: Some(BinaryOverrideTarget::Mpv),
                is_overridden: self.settings.mpv_path_override.is_some(),
            },
            ToolRow {
                id: "ytdlp",
                name: "yt-dlp (web downloads)",
                path: self
                    .binaries
                    .yt_dlp
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ytdlp.clone(),
                override_target: Some(BinaryOverrideTarget::YtDlp),
                is_overridden: self.settings.ytdlp_path_override.is_some(),
            },
            ToolRow {
                id: "ytdlp-rs",
                name: "yt-dlp-rs (native Rust downloader)",
                path: self
                    .binaries
                    .yt_dlp_rs
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ytdlp_rs.clone(),
                override_target: Some(BinaryOverrideTarget::YtDlpRs),
                is_overridden: self.settings.ytdlp_rs_path_override.is_some(),
            },
            ToolRow {
                id: "deno",
                name: "deno (yt-dlp JS runtime)",
                path: self
                    .binaries
                    .deno
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.deno.clone(),
                override_target: Some(BinaryOverrideTarget::Deno),
                is_overridden: self.settings.deno_path_override.is_some(),
            },
            ToolRow {
                id: "whisper",
                name: "whisper (speech-to-text)",
                path: whisper_status_path,
                version: self.versions.whisper.clone(),
                override_target: Some(BinaryOverrideTarget::Whisper),
                is_overridden: self.settings.whisper_path_override.is_some(),
            },
            ToolRow {
                id: "silero_vad",
                name: "Silero VAD model (ggml)",
                path: self
                    .binaries
                    .silero_vad
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self
                    .cached_silero_size_kb
                    .map(|kb| format!("{kb} KB GGML model")),
                override_target: Some(BinaryOverrideTarget::SileroVad),
                is_overridden: self.settings.silero_vad_model_override.is_some(),
            },
            ToolRow {
                id: "wav2vec2",
                name: "wav2vec2 forced aligner (Candle)",
                path: Some(
                    self.cached_w2v_model
                        .as_ref()
                        .map(|p| format!("Built-in Candle engine · Model: {}", p.display()))
                        .unwrap_or_else(|| {
                            "Built-in Candle engine ready (select model folder in Settings → Transcription)"
                                .to_string()
                        }),
                ),
                version: Some("Pure-Rust Wav2Vec2ForCTC + Viterbi CTC aligner".to_string()),
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "rclone",
                name: "rclone (cloud delivery)",
                path: self
                    .binaries
                    .rclone
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.rclone.clone(),
                override_target: Some(BinaryOverrideTarget::Rclone),
                is_overridden: self.settings.rclone_path_override.is_some(),
            },
            ToolRow {
                id: "tesseract",
                name: "tesseract (PGS / VOBSUB bitmap subtitle OCR)",
                path: self
                    .binaries
                    .tesseract
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.tesseract.clone(),
                override_target: Some(BinaryOverrideTarget::Tesseract),
                is_overridden: self.settings.tesseract_path_override.is_some(),
            },
            ToolRow {
                id: "mkvextract",
                name: "mkvextract (embedded DVD VOBSUB extraction)",
                path: self
                    .binaries
                    .mkvextract
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self
                    .tool_diagnostics
                    .iter()
                    .find(|d| d.id == "mkvextract")
                    .and_then(|d| d.version.clone()),
                override_target: None,
                is_overridden: false,
            },
            ToolRow {
                id: "avmenc",
                name: "avmenc (experimental AV2 encoder)",
                path: self
                    .binaries
                    .avmenc
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.avmenc.clone(),
                override_target: Some(BinaryOverrideTarget::Avmenc),
                is_overridden: self.settings.avmenc_path_override.is_some(),
            },
            ToolRow {
                id: "avmdec",
                name: "avmdec (experimental AV2 decoder)",
                path: self
                    .binaries
                    .avmdec
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.avmdec.clone(),
                override_target: Some(BinaryOverrideTarget::Avmdec),
                is_overridden: self.settings.avmdec_path_override.is_some(),
            },
            ToolRow {
                id: "ssimulacra2",
                name: "ssimulacra2_rs (perceptual quality analytics)",
                path: self
                    .binaries
                    .ssimulacra2
                    .as_ref()
                    .map(|p| p.display().to_string()),
                version: self.versions.ssimulacra2.clone(),
                override_target: Some(BinaryOverrideTarget::Ssimulacra2),
                is_overridden: self.settings.ssimulacra2_path_override.is_some(),
            },
            {
                let (backend_path, helpers) = if let Some(cap) = &self.cached_capture_caps {
                    let bp = cap
                        .gpu_screen_recorder
                        .as_ref()
                        .or(cap.wl_screenrec.as_ref())
                        .or(cap.wf_recorder.as_ref())
                        .or(cap.ffmpeg.as_ref())
                        .map(|p| p.display().to_string());
                    #[cfg(target_os = "macos")]
                    let h = format!(
                        "Backend: {} · Preview (screencapture): {}",
                        cap.preferred_backend()
                            .map(|b| b.label())
                            .unwrap_or("None"),
                        if cap.can_preview() { "yes" } else { "no" },
                    );
                    #[cfg(not(target_os = "macos"))]
                    let h = format!(
                        "Backend: {} · Region (slurp): {} · Preview (grim): {}",
                        cap.preferred_backend()
                            .map(|b| b.label())
                            .unwrap_or("None"),
                        if cap.slurp.is_some() { "yes" } else { "no" },
                        if cap.grim.is_some() { "yes" } else { "no" },
                    );
                    (bp, Some(h))
                } else {
                    (None, Some("Scanning screen capture backends…".to_string()))
                };
                ToolRow {
                    id: "screen_capture",
                    name: "Screen Capture backend",
                    path: backend_path,
                    version: helpers,
                    override_target: None,
                    is_overridden: false,
                }
            },
        ];

        let cfg_path = AppSettings::config_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Unavailable".to_string());

        let caps_summary = format!(
            "FFmpeg built-in filters:  af_whisper: {}  ·  libvmaf: {}",
            if self.versions.ffmpeg_whisper_ok {
                "enabled"
            } else {
                "absent"
            },
            if self.versions.ffmpeg_vmaf_ok {
                "enabled"
            } else {
                "absent"
            }
        );

        let tools_box = self.section_box(
            "Bundled & System Media Tools",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_xs().text_color(rgb(0x93c5fd)).child(caps_summary))
                .children(rows.into_iter().map(|row| {
                    let ok = row.path.is_some();
                    let target = row.override_target;
                    let row_name = row.name;
                    div()
                        .p_2()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child(row.name),
                                        )
                                        .when(row.is_overridden, |el| {
                                            el.child(
                                                div()
                                                    .px_1()
                                                    .rounded(px(4.0))
                                                    .bg(rgba(0x2563eb44))
                                                    .text_xs()
                                                    .text_color(rgb(0x93c5fd))
                                                    .child("Custom Path"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if ok {
                                                    rgb(0x86efac)
                                                } else {
                                                    rgb(0xfca5a5)
                                                })
                                                .child(if ok { "Detected" } else { "Not Found" }),
                                        )
                                        .when(!ok, |el| {
                                            let jump_tab = match row.id {
                                                "ytdlp" | "ytdlp-rs" | "deno" => {
                                                    Some(SettingsTab::Downloads)
                                                }
                                                "whisper" | "silero_vad" | "wav2vec2" => {
                                                    Some(SettingsTab::Transcription)
                                                }
                                                "rclone" => Some(SettingsTab::Upload),
                                                "tesseract" => Some(SettingsTab::Ocr),
                                                "ssimulacra2" => Some(SettingsTab::Analytics),
                                                "amc-mcp" => Some(SettingsTab::AgentAccess),
                                                "bmxtranswrap" | "raw2bmx" | "mxf2raw"
                                                | "avmenc" | "avmdec" => Some(SettingsTab::Presets),
                                                _ => None,
                                            };
                                            el.when_some(jump_tab, |el, target_tab| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "tool-cfg-{}",
                                                        row.id
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Configure →")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.tab = target_tab;
                                                        cx.notify();
                                                    })),
                                                )
                                            })
                                        })
                                        .when_some(target, |el, tgt| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "tool-ov-{}",
                                                    row.id
                                                )))
                                                .outline()
                                                .xsmall()
                                                .label("Override…")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.pick_binary_override(row_name, tgt, cx);
                                                })),
                                            )
                                            .when(row.is_overridden, |el| {
                                                el.child(
                                                    Button::new(SharedString::from(format!(
                                                        "tool-clr-{}",
                                                        row.id
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Reset")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.set_binary_override(tgt, None, cx);
                                                    })),
                                                )
                                            })
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(muted)
                                .child(
                                    row.path
                                        .unwrap_or_else(|| "Install or set AMC_*_PATH".into()),
                                ),
                        )
                        .when_some(row.version, |el, v| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(rgb(0x93c5fd))
                                    .truncate()
                                    .child(v),
                            )
                        })
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .pt_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono)
                                .text_color(muted)
                                .child(format!("Config: {cfg_path}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("export-settings-snap")
                                        .outline()
                                        .xsmall()
                                        .label("Export Settings…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_settings_snapshot_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("import-settings-snap")
                                        .outline()
                                        .xsmall()
                                        .label("Import Settings…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_settings_snapshot_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("copy-diag-report")
                                        .outline()
                                        .xsmall()
                                        .label("Copy Diagnostics")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let report = format_diagnostics_report(
                                                &this.tool_diagnostics,
                                                &this.model_diagnostics,
                                            );
                                            cx.write_to_clipboard(ClipboardItem::new_string(report));
                                            this.settings_notice = Some(
                                                "Copied tool & model diagnostics report to clipboard."
                                                    .into(),
                                            );
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("redetect-tools")
                                        .outline()
                                        .xsmall()
                                        .label("Re-Detect Binaries")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.binaries =
                                                MediaBinaries::discover_from_settings(&this.settings);
                                            cx.emit(SettingsEvent::RedetectBinaries);
                                            this.refresh_versions(cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .when_some(self.settings_notice.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .when(!self.tool_diagnostics.is_empty(), |el| {
                    let diags = self.tool_diagnostics.clone();
                    let unhealthy_count = diags
                        .iter()
                        .filter(|d| d.path.is_some() && !d.is_healthy())
                        .count();
                    el.child(
                        div()
                            .mt_2()
                            .p_2p5()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(if unhealthy_count > 0 {
                                design::banner::WARNING.border
                            } else {
                                design::ring::SUBTLE
                            })
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(fg)
                                            .child("Binary Architecture & Health Diagnostics"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if unhealthy_count > 0 {
                                                rgb(0xfde047)
                                            } else {
                                                rgb(0x86efac)
                                            })
                                            .child(if unhealthy_count > 0 {
                                                format!("{unhealthy_count} issue(s) detected")
                                            } else {
                                                format!(
                                                    "{}/{} binaries healthy",
                                                    diags.iter().filter(|d| d.is_healthy()).count(),
                                                    diags.len()
                                                )
                                            }),
                                    ),
                            )
                            .children(diags.into_iter().map(|d| {
                                let healthy = d.is_healthy();
                                let present = d.path.is_some();
                                let status_color = if healthy {
                                    rgb(0x86efac)
                                } else if present {
                                    rgb(0xfde047)
                                } else {
                                    rgb(0x94949e)
                                };
                                let status_text = if healthy {
                                    format!("OK · {}", d.architecture)
                                } else if let Some(ref fail) = d.failure {
                                    format!("Issue · {fail}")
                                } else if !present {
                                    "Not installed".to_string()
                                } else if !d.executable {
                                    "Not executable".to_string()
                                } else if !d.compatible {
                                    format!("Incompatible arch ({})", d.architecture)
                                } else {
                                    d.architecture.clone()
                                };
                                let detail = d
                                    .note
                                    .clone()
                                    .or_else(|| d.version.clone())
                                    .or_else(|| d.path.as_ref().map(|p| p.display().to_string()));
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(div().text_color(fg).child(d.name))
                                            .when_some(detail, |row, text| {
                                                row.child(
                                                    div()
                                                        .text_color(muted)
                                                        .truncate()
                                                        .child(text),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(status_color)
                                            .child(status_text),
                                    )
                            })),
                    )
                })
                .when(!self.model_diagnostics.is_empty(), |el| {
                    let models = self.model_diagnostics.clone();
                    el.child(
                        div()
                            .mt_2()
                            .p_2p5()
                            .rounded(design::radius::SM)
                            .bg(design::surface::SUBSURFACE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child("Local AI / Speech Model Diagnostics"),
                            )
                            .children(models.into_iter().map(|m| {
                                let size_lbl = m
                                    .size_bytes
                                    .map(format_bytes)
                                    .unwrap_or_else(|| "—".to_string());
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(div().text_color(fg).child(m.name))
                                            .child(
                                                div()
                                                    .text_color(muted)
                                                    .truncate()
                                                    .child(m.message),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(if m.available {
                                                rgb(0x86efac)
                                            } else {
                                                rgb(0xfca5a5)
                                            })
                                            .child(if m.available {
                                                format!("Ready ({size_lbl})")
                                            } else {
                                                "Missing".to_string()
                                            }),
                                    )
                            })),
                    )
                })
                .child({
                    let caps = &self.versions.ffmpeg_caps;
                    let cap_badges: [(&str, bool); 15] = [
                        ("libx264", caps.libx264),
                        ("libx265", caps.libx265),
                        ("SVT-AV1", caps.libsvtav1),
                        ("VP9", caps.libvpx_vp9),
                        ("ProRes", caps.prores_ks),
                        ("H.264 NVENC", caps.h264_nvenc),
                        ("HEVC NVENC", caps.hevc_nvenc),
                        ("H.264 VAAPI", caps.h264_vaapi),
                        ("HEVC VAAPI", caps.hevc_vaapi),
                        ("H.264 VideoToolbox", caps.h264_videotoolbox),
                        ("HEVC VideoToolbox", caps.hevc_videotoolbox),
                        ("libvmaf", caps.libvmaf),
                        ("XPSNR", caps.xpsnr_filter),
                        ("af_whisper", caps.whisper_filter),
                        ("loudnorm", caps.loudnorm_filter),
                    ];
                    div()
                        .pt_2()
                        .border_t(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child("FFMPEG ENCODER & FILTER CAPABILITIES"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .children(cap_badges.into_iter().map(|(label, ok)| {
                                    let tint = if ok {
                                        design::chip::GREEN
                                    } else {
                                        design::chip::NEUTRAL
                                    };
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(design::radius::XS)
                                        .bg(tint.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(tint.border)
                                        .text_xs()
                                        .text_color(if ok {
                                            Hsla::from(tint.fg)
                                        } else {
                                            muted
                                        })
                                        .child(if ok {
                                            format!("✓ {label}")
                                        } else {
                                            format!("· {label}")
                                        })
                                })),
                        )
                })
                .into_any_element(),
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(tools_box)
            .into_any_element()
    }

    pub(super) fn render_updates_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let updates_card = self.section_box(
            "Application Updates",
            div()
                .flex()
                .flex_col()
                .gap_2p5()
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
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(fg)
                                        .child(format!(
                                            "Current Version: v{}",
                                            env!("CARGO_PKG_VERSION")
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Checks GitHub Releases on demand (no background telemetry)."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("t-check-updates")
                                        .primary()
                                        .xsmall()
                                        .disabled(self.update_check_running)
                                        .label(if self.update_check_running {
                                            "Checking…"
                                        } else {
                                            "Check for Updates"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.check_for_updates(cx);
                                        })),
                                )
                                .child(
                                    Button::new("t-open-releases")
                                        .outline()
                                        .xsmall()
                                        .label("GitHub Releases")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/aagedal/aagedal-media-converter-rs/releases");
                                        }),
                                ),
                        ),
                )
                .child(self.pill_row(
                    "Auto-Check",
                    std::iter::once({
                        let on = self.settings.auto_check_updates;
                        let b = Button::new("t-auto-upd").xsmall().label(if on {
                            "Check Automatically: On"
                        } else {
                            "Check Automatically: Off"
                        });
                        let b = if on { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.settings.auto_check_updates = !this.settings.auto_check_updates;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    })
                    .chain(UpdateCheckFrequency::ALL.iter().copied().map(|freq| {
                        let active = self.settings.update_check_frequency == freq;
                        let b = Button::new(SharedString::from(format!("t-upd-f-{freq:?}")))
                            .xsmall()
                            .disabled(!self.settings.auto_check_updates)
                            .label(freq.label());
                        let b = if active { b.primary() } else { b.ghost() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.update_check_frequency = freq;
                            this.commit(cx);
                        }))
                        .into_any_element()
                    }))
                    .collect(),
                    cx,
                ))
                .when_some(self.settings.last_update_check_utc, |el, ts| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Last checked: {} UTC", format_utc_timestamp(ts))),
                    )
                })
                .when_some(self.update_check_result.clone(), |el, res| match res {
                    Ok(info) => {
                        let tint = if info.update_available {
                            design::chip::AMBER
                        } else {
                            design::chip::GREEN
                        };
                        let rel_url = info.release_url.clone();
                        el.child(
                            div()
                                .p_2()
                                .rounded(design::radius::SM)
                                .bg(tint.bg)
                                .border(design::HAIRLINE)
                                .border_color(tint.border)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tint.fg)
                                                .child(if info.update_available {
                                                    format!(
                                                        "Update available: v{} (installed: v{})",
                                                        info.latest_version, info.current_version
                                                    )
                                                } else {
                                                    format!(
                                                        "Up to date (latest release: v{})",
                                                        info.latest_version
                                                    )
                                                }),
                                        )
                                        .when(info.update_available, |el| {
                                            el.child(
                                                Button::new("t-open-new-rel")
                                                    .primary()
                                                    .xsmall()
                                                    .label("Download Release")
                                                    .on_click(move |_, _, cx| {
                                                        cx.open_url(&rel_url);
                                                    }),
                                            )
                                        }),
                                )
                                .when_some(info.release_notes, |el, notes| {
                                    let snippet: String = notes.chars().take(240).collect();
                                    el.child(div().text_xs().text_color(muted).child(snippet))
                                }),
                        )
                    }
                    Err(err) => el.child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(design::radius::SM)
                            .bg(design::chip::NEUTRAL.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::chip::NEUTRAL.border)
                            .text_xs()
                            .text_color(muted)
                            .child(err),
                    ),
                })
                .into_any_element(),
            cx,
        );
        div().flex().flex_col().gap_3().child(updates_card).into_any_element()
    }
}
