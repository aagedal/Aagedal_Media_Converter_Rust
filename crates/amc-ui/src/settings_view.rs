use amc_core::{
    AnimatedStillFormat, AppSettings, AudioBitrate, AudioOnlyFormat, CodecAudioFormat,
    CodecContainer, CodecQualityLevel, CodecResolutionLimit, CustomPresetSlot, DnxHrContainer,
    DnxHrProfile, EncodingSpeed, ExportPreset, HardwareAccel, ProResProfile, render_filename_stem,
};
use amc_media::{MediaBinaries, probe_tool_version};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Presets,
    CustomSlots,
    WatchFolder,
    Tools,
}

impl SettingsTab {
    pub const ALL: &'static [Self] = &[
        Self::General,
        Self::Presets,
        Self::CustomSlots,
        Self::WatchFolder,
        Self::Tools,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General & Naming",
            Self::Presets => "Presets & Hardware",
            Self::CustomSlots => "Custom FFmpeg Slots",
            Self::WatchFolder => "Watch Folder",
            Self::Tools => "Tools & Diagnostics",
        }
    }
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    Updated(Box<AppSettings>),
    RedetectBinaries,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct ToolVersions {
    pub ffmpeg: Option<String>,
    pub ffprobe: Option<String>,
    pub ytdlp: Option<String>,
    pub mpv: Option<String>,
}

pub struct SettingsView {
    tab: SettingsTab,
    settings: AppSettings,
    binaries: MediaBinaries,
    libmpv_ok: bool,
    versions: ToolVersions,
    active_slot: usize,
    syncing_inputs: bool,
    filename_template_input: Entity<InputState>,
    custom_name_input: Entity<InputState>,
    custom_suffix_input: Entity<InputState>,
    custom_ext_input: Entity<InputState>,
    custom_args_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
    pub fn new(
        settings: AppSettings,
        binaries: MediaBinaries,
        libmpv_ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filename_template_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("{name}{suffix}");
            s.set_value(settings.filename_template.clone(), window, cx);
            s
        });

        let slot0 = settings
            .preset_options
            .custom_slots
            .first()
            .cloned()
            .unwrap_or_else(|| CustomPresetSlot::defaults().remove(0));

        let custom_name_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Preset display name");
            s.set_value(slot0.name.clone(), window, cx);
            s
        });
        let custom_suffix_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("_custom1");
            s.set_value(slot0.suffix.clone(), window, cx);
            s
        });
        let custom_ext_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("mp4");
            s.set_value(slot0.extension.clone(), window, cx);
            s
        });
        let custom_args_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx)
                .placeholder("-c:v libx264 -crf 20 -c:a aac -b:a 192k");
            s.set_value(slot0.ffmpeg_args.clone(), window, cx);
            s
        });

        let sub_tpl = cx.subscribe_in(
            &filename_template_input,
            window,
            |this, state, event, _, cx| {
                if this.syncing_inputs {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.settings.filename_template = state.read(cx).value().to_string();
                    this.commit(cx);
                }
            },
        );
        let sub_name = cx.subscribe_in(&custom_name_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].name = v;
                this.commit(cx);
            }
        });
        let sub_suffix = cx.subscribe_in(
            &custom_suffix_input,
            window,
            |this, state, event, _, cx| {
                if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                    let v = state.read(cx).value().to_string();
                    this.ensure_slots();
                    this.settings.preset_options.custom_slots[this.active_slot].suffix = v;
                    this.commit(cx);
                }
            },
        );
        let sub_ext = cx.subscribe_in(&custom_ext_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].extension = v;
                this.commit(cx);
            }
        });
        let sub_args = cx.subscribe_in(&custom_args_input, window, |this, state, event, _, cx| {
            if !this.syncing_inputs && matches!(event, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                this.ensure_slots();
                this.settings.preset_options.custom_slots[this.active_slot].ffmpeg_args = v;
                this.commit(cx);
            }
        });

        let mut view = Self {
            tab: SettingsTab::General,
            settings,
            binaries,
            libmpv_ok,
            versions: ToolVersions::default(),
            active_slot: 0,
            syncing_inputs: false,
            filename_template_input,
            custom_name_input,
            custom_suffix_input,
            custom_ext_input,
            custom_args_input,
            _subscriptions: vec![sub_tpl, sub_name, sub_suffix, sub_ext, sub_args],
        };
        view.refresh_versions(cx);
        view
    }

    pub fn sync_from_app(
        &mut self,
        settings: AppSettings,
        binaries: MediaBinaries,
        libmpv_ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings;
        self.binaries = binaries;
        self.libmpv_ok = libmpv_ok;
        self.syncing_inputs = true;
        let tpl = self.settings.filename_template.clone();
        self.filename_template_input.update(cx, |i, cx| {
            i.set_value(tpl, window, cx);
        });
        self.syncing_inputs = false;
        self.load_slot_into_inputs(self.active_slot, window, cx);
        self.refresh_versions(cx);
        cx.notify();
    }

    fn ensure_slots(&mut self) {
        if self.settings.preset_options.custom_slots.len() < 5 {
            self.settings.preset_options.custom_slots = CustomPresetSlot::defaults();
        }
    }

    fn load_slot_into_inputs(&mut self, slot_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_slots();
        self.active_slot = slot_idx.min(4);
        let slot = self.settings.preset_options.custom_slots[self.active_slot].clone();
        self.syncing_inputs = true;
        self.custom_name_input
            .update(cx, |i, cx| i.set_value(slot.name, window, cx));
        self.custom_suffix_input
            .update(cx, |i, cx| i.set_value(slot.suffix, window, cx));
        self.custom_ext_input
            .update(cx, |i, cx| i.set_value(slot.extension, window, cx));
        self.custom_args_input
            .update(cx, |i, cx| i.set_value(slot.ffmpeg_args, window, cx));
        self.syncing_inputs = false;
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let _ = self.settings.save();
        cx.emit(SettingsEvent::Updated(Box::new(self.settings.clone())));
        cx.notify();
    }

    fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        cx.spawn(async move |this, cx| {
            let versions = cx
                .background_executor()
                .spawn(async move {
                    ToolVersions {
                        ffmpeg: bins
                            .ffmpeg
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "-version")),
                        ffprobe: bins
                            .ffprobe
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "-version")),
                        ytdlp: bins
                            .yt_dlp
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "--version")),
                        mpv: bins
                            .mpv
                            .as_deref()
                            .and_then(|p| probe_tool_version(p, "--version")),
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.versions = versions;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_folder(&mut self, title: &'static str, target: FolderTarget, cx: &mut Context<Self>) {
        let initial = match target {
            FolderTarget::Output => Some(self.settings.output_dir.clone()),
            FolderTarget::Download => Some(self.settings.download_dir.clone()),
            FolderTarget::Watch => self.settings.watch_folder_path.clone(),
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut d = rfd::FileDialog::new().set_title(title);
                    if let Some(dir) = initial
                        && dir.is_dir()
                    {
                        d = d.set_directory(&dir);
                    }
                    d.pick_folder()
                })
                .await;

            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    match target {
                        FolderTarget::Output => view.settings.output_dir = dir,
                        FolderTarget::Download => view.settings.download_dir = dir,
                        FolderTarget::Watch => view.settings.watch_folder_path = Some(dir),
                    }
                    view.commit(cx);
                });
            }
        })
        .detach();
    }

    fn section_box(&self, title: &str, content: AnyElement, cx: &App) -> AnyElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .p_4()
            .rounded(px(8.0))
            .bg(rgb(0x181a20))
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(title.to_uppercase()),
            )
            .child(content)
            .into_any_element()
    }

    fn render_general_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let suffix = self
            .settings
            .default_preset
            .file_suffix(&self.settings.preset_options);
        let ext = self
            .settings
            .default_preset
            .output_extension(&self.settings.preset_options, None);
        let preview_name = format!(
            "{}.{ext}",
            render_filename_stem(
                &self.settings.filename_template,
                "A001_C004",
                &suffix,
                suffix.trim_start_matches('_'),
                Some("1080p")
            )
        );

        let folders_card = self.section_box(
            "Default Directories",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Output Folder"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(self.settings.output_dir.display().to_string()),
                                ),
                        )
                        .child(
                            Button::new("set-out-dir")
                                .outline()
                                .xsmall()
                                .label("Choose…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder(
                                        "Select Default Output Folder",
                                        FolderTarget::Output,
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Web Downloads Folder (yt-dlp)"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .text_color(fg)
                                        .child(self.settings.download_dir.display().to_string()),
                                ),
                        )
                        .child(
                            Button::new("set-dl-dir")
                                .outline()
                                .xsmall()
                                .label("Choose…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder(
                                        "Select Web Download Folder",
                                        FolderTarget::Download,
                                        cx,
                                    );
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let naming_card = self.section_box(
            "Filename Template",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(Input::new(&self.filename_template_input).small())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_xs()
                        .child(
                            div()
                                .text_color(muted)
                                .child("Tokens: {name}  {suffix}  {preset}  {resolution}  {date}"),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_color(rgb(0x93c5fd))
                                .child(format!("Preview: {preview_name}")),
                        ),
                )
                .into_any_element(),
            cx,
        );

        let preserve = self.settings.preset_options.preserve_metadata;
        let overwrite = self.settings.overwrite_existing;
        let behavior_card = self.section_box(
            "Output Behavior",
            div()
                .flex()
                .flex_wrap()
                .gap_6()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(muted).child("Metadata:"))
                        .child({
                            let b = Button::new("s-meta-keep").xsmall().label("Preserve");
                            let b = if preserve { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.preserve_metadata = true;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-meta-strip").xsmall().label("Strip");
                            let b = if !preserve { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.preset_options.preserve_metadata = false;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xs().text_color(muted).child("Existing Files:"))
                        .child({
                            let b = Button::new("s-ov-num").xsmall().label("Auto-Number (_1)");
                            let b = if !overwrite { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.overwrite_existing = false;
                                this.commit(cx);
                            }))
                        })
                        .child({
                            let b = Button::new("s-ov-yes").xsmall().label("Overwrite");
                            let b = if overwrite { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.overwrite_existing = true;
                                this.commit(cx);
                            }))
                        }),
                )
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(folders_card)
            .child(naming_card)
            .child(behavior_card)
            .into_any_element()
    }

    fn render_presets_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let opts = &self.settings.preset_options;

        let pill_row = |label: &'static str, btns: Vec<AnyElement>| -> AnyElement {
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(div().w(px(140.0)).text_xs().text_color(muted).child(label))
                .children(btns)
                .into_any_element()
        };

        let delivery_card = self.section_box(
            "H.264 / H.265 / AV1 / VP9 Defaults",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(pill_row(
                    "Hardware Accel",
                    HardwareAccel::all()
                        .iter()
                        .copied()
                        .map(|hw| {
                            let b = Button::new(SharedString::from(format!("sp-hw-{hw:?}")))
                                .xsmall()
                                .label(hw.label());
                            let b = if opts.hardware_accel == hw {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.hardware_accel = hw;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Container",
                    CodecContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let b = Button::new(SharedString::from(format!("sp-c-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let b = if opts.container == c {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.container = c;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Quality (CRF)",
                    CodecQualityLevel::ALL
                        .iter()
                        .copied()
                        .map(|q| {
                            let b = Button::new(SharedString::from(format!("sp-q-{q:?}")))
                                .xsmall()
                                .label(q.label());
                            let b = if opts.quality == q {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.quality = q;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Speed",
                    EncodingSpeed::ALL
                        .iter()
                        .copied()
                        .map(|sp| {
                            let b = Button::new(SharedString::from(format!("sp-s-{sp:?}")))
                                .xsmall()
                                .label(sp.label());
                            let b = if opts.speed == sp {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.speed = sp;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Max Resolution",
                    CodecResolutionLimit::ALL
                        .iter()
                        .copied()
                        .map(|r| {
                            let b = Button::new(SharedString::from(format!("sp-r-{r:?}")))
                                .xsmall()
                                .label(r.label());
                            let b = if opts.resolution_limit == r {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.resolution_limit = r;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Audio Codec",
                    CodecAudioFormat::ALL
                        .iter()
                        .copied()
                        .map(|a| {
                            let b = Button::new(SharedString::from(format!("sp-a-{a:?}")))
                                .xsmall()
                                .label(a.label());
                            let b = if opts.audio_format == a {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.audio_format = a;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Audio Bitrate",
                    AudioBitrate::ALL
                        .iter()
                        .copied()
                        .map(|br| {
                            let b = Button::new(SharedString::from(format!("sp-br-{br:?}")))
                                .xsmall()
                                .label(br.label());
                            let b = if opts.audio_bitrate == br {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.audio_bitrate = br;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .into_any_element(),
            cx,
        );

        let intermediate_card = self.section_box(
            "Editing, Audio-Only & Animated Still Defaults",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(pill_row(
                    "ProRes Profile",
                    ProResProfile::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let b = Button::new(SharedString::from(format!("sp-pr-{p:?}")))
                                .xsmall()
                                .label(p.label());
                            let b = if opts.prores_profile == p {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.prores_profile = p;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "DNxHR Profile",
                    DnxHrProfile::ALL
                        .iter()
                        .copied()
                        .map(|p| {
                            let b = Button::new(SharedString::from(format!("sp-dnx-{p:?}")))
                                .xsmall()
                                .label(p.label());
                            let b = if opts.dnxhr_profile == p {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.dnxhr_profile = p;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "DNxHR Container",
                    DnxHrContainer::ALL
                        .iter()
                        .copied()
                        .map(|c| {
                            let b = Button::new(SharedString::from(format!("sp-dnxc-{c:?}")))
                                .xsmall()
                                .label(c.label());
                            let b = if opts.dnxhr_container == c {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.dnxhr_container = c;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Audio Only Format",
                    AudioOnlyFormat::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let b = Button::new(SharedString::from(format!("sp-ao-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let b = if opts.audio_only_format == f {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.audio_only_format = f;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .child(pill_row(
                    "Animated Still",
                    AnimatedStillFormat::ALL
                        .iter()
                        .copied()
                        .map(|f| {
                            let b = Button::new(SharedString::from(format!("sp-as-{f:?}")))
                                .xsmall()
                                .label(f.label());
                            let b = if opts.animated_still_format == f {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.preset_options.animated_still_format = f;
                                this.commit(cx);
                            }))
                            .into_any_element()
                        })
                        .collect(),
                ))
                .into_any_element(),
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(delivery_card)
            .child(intermediate_card)
            .into_any_element()
    }

    fn render_custom_slots_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let slot_presets = [
            ExportPreset::Custom1,
            ExportPreset::Custom2,
            ExportPreset::Custom3,
            ExportPreset::Custom4,
            ExportPreset::Custom5,
        ];

        self.section_box(
            "Custom FFmpeg Preset Slots (1–5)",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(slot_presets.iter().enumerate().map(|(idx, p)| {
                            let label = p.resolved_display_name(&self.settings.preset_options);
                            let btn = Button::new(SharedString::from(format!("slot-tab-{idx}")))
                                .xsmall()
                                .label(label);
                            let btn = if self.active_slot == idx {
                                btn.primary()
                            } else {
                                btn.outline()
                            };
                            btn.on_click(cx.listener(move |this, _, window, cx| {
                                this.load_slot_into_inputs(idx, window, cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Display Name"))
                                .child(Input::new(&self.custom_name_input).small()),
                        )
                        .child(
                            div()
                                .w(px(140.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("File Suffix"))
                                .child(Input::new(&self.custom_suffix_input).small()),
                        )
                        .child(
                            div()
                                .w(px(100.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(muted).child("Extension"))
                                .child(Input::new(&self.custom_ext_input).small()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("FFmpeg Output Arguments (inserted after `-i <input>`)"),
                        )
                        .child(Input::new(&self.custom_args_input).small()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Changes save automatically to settings.toml and appear under the Custom preset category."),
                        )
                        .child(
                            Button::new("reset-custom-slot")
                                .ghost()
                                .xsmall()
                                .label("Reset Slot to Default")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let idx = this.active_slot;
                                    let defaults = CustomPresetSlot::defaults();
                                    if let Some(def) = defaults.get(idx).cloned() {
                                        this.ensure_slots();
                                        this.settings.preset_options.custom_slots[idx] = def;
                                        this.commit(cx);
                                        this.load_slot_into_inputs(idx, window, cx);
                                    }
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        )
    }

    fn render_watch_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let active = self.settings.watch_folder_enabled;
        let auto = self.settings.watch_folder_auto_convert;
        let folder_str = self
            .settings
            .watch_folder_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Not configured".to_string());

        self.section_box(
            "Automated Watch Folder",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(div().text_xs().text_color(muted).child("Watched Directory"))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(mono)
                                        .text_color(fg)
                                        .child(folder_str),
                                ),
                        )
                        .child(
                            Button::new("sw-pick")
                                .outline()
                                .xsmall()
                                .label("Choose Folder…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_folder("Select Watch Folder", FolderTarget::Watch, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child({
                            let b = Button::new("sw-enable").xsmall().label(if active {
                                "Watch Mode: Enabled"
                            } else {
                                "Watch Mode: Disabled"
                            });
                            let b = if active { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                if this.settings.watch_folder_path.is_some() {
                                    this.settings.watch_folder_enabled =
                                        !this.settings.watch_folder_enabled;
                                    this.commit(cx);
                                }
                            }))
                        })
                        .child({
                            let b = Button::new("sw-auto").xsmall().label(if auto {
                                "Auto-Convert: On"
                            } else {
                                "Auto-Convert: Off"
                            });
                            let b = if auto { b.primary() } else { b.outline() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.settings.watch_folder_auto_convert =
                                    !this.settings.watch_folder_auto_convert;
                                this.commit(cx);
                            }))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Files are checked for size & modification-time stability across two consecutive scans before being queued, preventing partial transfers from starting early."),
                )
                .into_any_element(),
            cx,
        )
    }

    fn render_tools_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let rows: Vec<(&str, Option<String>, Option<String>)> = vec![
            (
                "ffmpeg",
                self.binaries
                    .ffmpeg
                    .as_ref()
                    .map(|p| p.display().to_string()),
                self.versions.ffmpeg.clone(),
            ),
            (
                "ffprobe",
                self.binaries
                    .ffprobe
                    .as_ref()
                    .map(|p| p.display().to_string()),
                self.versions.ffprobe.clone(),
            ),
            (
                "yt-dlp",
                self.binaries
                    .yt_dlp
                    .as_ref()
                    .map(|p| p.display().to_string()),
                self.versions.ytdlp.clone(),
            ),
            (
                "mpv CLI",
                self.binaries.mpv.as_ref().map(|p| p.display().to_string()),
                self.versions.mpv.clone(),
            ),
            (
                "whisper (transcription)",
                self.binaries
                    .whisper
                    .as_ref()
                    .map(|p| p.display().to_string()),
                None,
            ),
            (
                "rclone (cloud upload)",
                self.binaries
                    .rclone
                    .as_ref()
                    .map(|p| p.display().to_string()),
                None,
            ),
            (
                "libmpv (embedded)",
                if self.libmpv_ok {
                    Some("Loaded via runtime FFI (MPV_RENDER_API_TYPE_SW)".to_string())
                } else {
                    None
                },
                None,
            ),
        ];

        let cfg_path = AppSettings::config_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "Unavailable".to_string());

        self.section_box(
            "Bundled & System Media Tools",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(rows.into_iter().map(|(name, path, version)| {
                    let ok = path.is_some();
                    div()
                        .p_2()
                        .rounded(px(6.0))
                        .bg(rgb(0x13151a))
                        .border_1()
                        .border_color(rgba(0xffffff10))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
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
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if ok {
                                            rgb(0x86efac)
                                        } else {
                                            rgb(0xfca5a5)
                                        })
                                        .child(if ok { "Detected" } else { "Not Found" }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(muted)
                                .child(path.unwrap_or_else(|| "Install or set AMC_*_PATH".into())),
                        )
                        .when_some(version, |el, v| {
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
                        .pt_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono)
                                .text_color(muted)
                                .child(format!("Config: {cfg_path}")),
                        )
                        .child(
                            Button::new("redetect-tools")
                                .outline()
                                .xsmall()
                                .label("Re-Detect Binaries")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.emit(SettingsEvent::RedetectBinaries);
                                    this.refresh_versions(cx);
                                })),
                        ),
                )
                .into_any_element(),
            cx,
        )
    }
}

#[derive(Clone, Copy)]
enum FolderTarget {
    Output,
    Download,
    Watch,
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let border = cx.theme().border;

        let body = match self.tab {
            SettingsTab::General => self.render_general_tab(cx),
            SettingsTab::Presets => self.render_presets_tab(cx),
            SettingsTab::CustomSlots => self.render_custom_slots_tab(cx),
            SettingsTab::WatchFolder => self.render_watch_tab(cx),
            SettingsTab::Tools => self.render_tools_tab(cx),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x111216))
            // Header
            .child(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .bg(rgb(0x16181e))
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child("Settings"),
                    )
                    .child(
                        Button::new("settings-close")
                            .ghost()
                            .xsmall()
                            .label("Back to Queue")
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(SettingsEvent::Close);
                            })),
                    ),
            )
            // Sidebar + content
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(
                        div()
                            .w(px(210.0))
                            .flex_shrink_0()
                            .h_full()
                            .p_3()
                            .bg(rgb(0x14161b))
                            .border_r_1()
                            .border_color(border)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(SettingsTab::ALL.iter().copied().map(|t| {
                                let active = self.tab == t;
                                let btn = Button::new(SharedString::from(format!("stab-{t:?}")))
                                    .small()
                                    .w_full()
                                    .label(t.label());
                                let btn = if active { btn.primary() } else { btn.ghost() };
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.tab = t;
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p_4()
                            .overflow_y_scroll()
                            .child(body),
                    ),
            )
    }
}
