use super::*;

impl SettingsView {
    /// Returns `true` when the user is currently recording a keyboard shortcut in Settings → Shortcuts.
    pub fn is_recording_shortcut(&self) -> bool {
        self.recording_command.is_some()
    }

    /// Cancels any active keyboard shortcut recording session (called when pressing Escape or leaving Settings).
    pub fn cancel_shortcut_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording_command.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn handle_shortcut_record_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        if self.recording_command.is_none() {
            if self.filezilla_review_sites.is_some() && event.keystroke.key == "escape" {
                self.cancel_filezilla_import(cx);
                cx.stop_propagation();
                return;
            }
            if self.show_builtin_shortcuts && event.keystroke.key == "escape" {
                self.show_builtin_shortcuts = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let mods = &event.keystroke.modifiers;
            if mods.alt || mods.shift {
                return;
            }
            let key = event.keystroke.key.as_str();
            // Cmd/Ctrl+F expands the sidebar and focuses the settings search (Swift ⌘F).
            if primary && key.eq_ignore_ascii_case("f") {
                self.focus_settings_search(window, cx);
                cx.stop_propagation();
                return;
            }
            // Swift SettingsView tab shortcuts: ⌃1…⌃9, ⌃0, ⌃A (Updates) and ⌃K (Shortcuts).
            // Digits also accept Cmd; letters need Ctrl so Cmd+A / Cmd+K stay free on macOS.
            let is_digit = key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
            let jump_modifier = if is_digit {
                primary
            } else {
                mods.control && !mods.platform
            };
            if jump_modifier && let Some(next_tab) = SettingsTab::for_quick_jump_key(key) {
                self.open_tab(next_tab, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let Some(cmd) = self.recording_command else {
            return;
        };
        let key = event.keystroke.key.as_str();
        // Ignore bare modifier presses
        if matches!(
            key,
            "control" | "shift" | "alt" | "platform" | "meta" | "super" | "command"
        ) {
            return;
        }
        cx.stop_propagation();
        if key == "escape" && !event.keystroke.modifiers.control && !event.keystroke.modifiers.platform {
            self.recording_command = None;
            self.shortcut_notice = Some("Shortcut recording cancelled.".into());
            cx.notify();
            return;
        }

        let slot = self.recording_slot;
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let binding = KeyBinding::new(
            key,
            primary,
            event.keystroke.modifiers.alt,
            event.keystroke.modifiers.shift,
        );
        self.apply_shortcut_assignment(cmd, slot, binding, cx);
    }

    pub(super) fn apply_shortcut_assignment(
        &mut self,
        cmd: ShortcutCommand,
        slot: ShortcutSlot,
        binding: KeyBinding,
        cx: &mut Context<Self>,
    ) {
        if let Some(conflict) = self.settings.shortcuts.find_conflict(cmd, &binding) {
            self.shortcut_notice = Some(format!(
                "{} is already bound to '{}' in {}. Click Reassign to swap, or press another key.",
                binding.display_label(),
                conflict.label(),
                cmd.scope().label()
            ));
            self.shortcut_conflict = Some((cmd, slot, conflict, binding));
            // Keep recording active on conflict so the user can immediately press another key
            // as instructed by the banner (or click Reassign / press Escape).
            self.recording_command = Some(cmd);
            cx.notify();
            return;
        }

        let display = binding.display_label();
        self.settings.shortcuts.set_binding_slot(cmd, slot, binding);
        self.shortcut_conflict = None;
        self.recording_command = None;
        let slot_tag = match slot {
            ShortcutSlot::Primary => "",
            ShortcutSlot::Secondary => " (secondary)",
        };
        self.shortcut_notice = Some(format!("Bound '{}'{slot_tag} to {display}.", cmd.label()));
        self.commit(cx);
    }

    pub(super) fn export_amckeys_dialog(&mut self, cx: &mut Context<Self>) {
        let json = match self
            .settings
            .shortcuts
            .export_amckeys_json(self.shortcut_preset_status().0)
        {
            Ok(j) => j,
            Err(e) => {
                self.shortcut_notice = Some(format!("Export failed: {e}"));
                cx.notify();
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Export Shortcuts Preset (.amckeys)")
                        .set_file_name("shortcuts.amckeys")
                        .add_filter("AMC Shortcuts", &["amckeys", "json"])
                        .save_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&path_bg, json) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.shortcut_notice = Some(match res {
                        Ok(()) => format!("Exported shortcuts to {}", path.display()),
                        Err(e) => format!("Failed to write .amckeys: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn import_amckeys_dialog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .set_title("Import Shortcuts Preset (.amckeys)")
                        .add_filter("AMC Shortcuts", &["amckeys", "json"])
                        .pick_file()?;
                    let res = std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|raw| {
                            ShortcutMap::import_amckeys_json(&raw).map_err(|e| e.to_string())
                        });
                    Some(res)
                })
                .await;
            if let Some(res) = picked {
                let _ = this.update(cx, |view, cx| match res {
                    Ok((name, map)) => {
                        view.request_shortcut_preset_action(
                            ShortcutPresetAction::Import(name, map),
                            cx,
                        );
                    }
                    Err(e) => {
                        view.shortcut_notice = Some(format!("Import failed: {e}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn shortcut_library(&mut self) -> ShortcutPresetLibrary<'_> {
        ShortcutPresetLibrary {
            current: &mut self.settings.shortcuts,
            presets: &mut self.settings.shortcut_presets,
            active: &mut self.settings.active_shortcut_preset,
        }
    }

    /// Active preset display name, whether it is the built-in preset, and whether the
    /// current shortcuts differ from it.
    fn shortcut_preset_status(&self) -> (String, bool, bool) {
        let mut current = self.settings.shortcuts.clone();
        let mut presets = self.settings.shortcut_presets.clone();
        let mut active = self.settings.active_shortcut_preset.clone();
        let lib = ShortcutPresetLibrary {
            current: &mut current,
            presets: &mut presets,
            active: &mut active,
        };
        (lib.active_display_name(), lib.is_built_in_active(), lib.is_modified())
    }

    fn close_shortcut_preset_prompts(&mut self) {
        self.recording_command = None;
        self.shortcut_conflict = None;
        self.shortcut_name_prompt = None;
        self.pending_shortcut_discard = None;
        self.confirm_delete_shortcut_preset = false;
    }

    /// Runs a preset change, first asking to discard unsaved shortcut changes (Swift parity).
    fn request_shortcut_preset_action(&mut self, action: ShortcutPresetAction, cx: &mut Context<Self>) {
        self.close_shortcut_preset_prompts();
        if self.shortcut_preset_status().2 {
            self.pending_shortcut_discard = Some(action);
            cx.notify();
        } else {
            self.perform_shortcut_preset_action(action, cx);
        }
    }

    fn perform_shortcut_preset_action(&mut self, action: ShortcutPresetAction, cx: &mut Context<Self>) {
        self.pending_shortcut_discard = None;
        let notice = match action {
            ShortcutPresetAction::SwitchTo(name) => {
                let mut lib = self.shortcut_library();
                if lib.apply(name.as_deref()) {
                    format!("Switched to “{}”.", lib.active_display_name())
                } else {
                    "That preset no longer exists.".to_string()
                }
            }
            ShortcutPresetAction::Import(name, map) => {
                let imported = self.shortcut_library().import(&name, map);
                format!("Imported “{imported}”.")
            }
        };
        self.shortcut_notice = Some(notice);
        self.commit(cx);
    }

    fn open_shortcut_name_prompt(
        &mut self,
        prompt: ShortcutNamePrompt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_shortcut_preset_prompts();
        let name = self
            .shortcut_library()
            .suggested_name(prompt == ShortcutNamePrompt::SaveAs);
        self.shortcut_preset_name_input.update(cx, |inp, cx| {
            inp.set_value(name, window, cx);
            inp.focus(window, cx);
        });
        self.shortcut_name_prompt = Some(prompt);
        cx.notify();
    }

    pub(super) fn submit_shortcut_name_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.shortcut_name_prompt else {
            return;
        };
        let name = self
            .shortcut_preset_name_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let mut lib = self.shortcut_library();
        let result = match prompt {
            ShortcutNamePrompt::SaveAs => {
                if lib.active_name() != Some(name.as_str())
                    && lib.presets.iter().any(|p| p.name == name)
                {
                    Err(format!(
                        "A preset named “{name}” already exists. Choose it and use Save, or pick another name."
                    ))
                } else {
                    lib.save(&name).map(|saved| format!("Saved “{saved}”."))
                }
            }
            ShortcutNamePrompt::Rename => lib
                .rename_active(&name)
                .map(|old| format!("Renamed “{old}” to “{name}”.")),
        };
        match result {
            Ok(msg) => {
                self.shortcut_name_prompt = None;
                self.shortcut_notice = Some(msg);
                self.commit(cx);
            }
            Err(err) => {
                self.shortcut_notice = Some(err);
                cx.notify();
            }
        }
    }

    /// Preset picker with the Modified badge and Save / Save As / Rename / Delete / Revert /
    /// Restore Defaults (Swift `ShortcutsSettingsView.presetBar`).
    fn render_shortcut_preset_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (active_title, built_in_active, modified) = self.shortcut_preset_status();
        let active_name = (!built_in_active).then(|| active_title.clone());
        let choices: Vec<(Option<String>, String)> = std::iter::once((
            None,
            amc_core::BUILT_IN_SHORTCUT_PRESET_NAME.to_string(),
        ))
        .chain(
            self.settings
                .shortcut_presets
                .iter()
                .map(|p| (Some(p.name.clone()), p.name.clone())),
        )
        .collect();

        let banner = |tint: design::TintStyle| {
            div()
                .px_3()
                .py_2()
                .rounded(design::radius::SM)
                .bg(tint.bg)
                .border(design::HAIRLINE)
                .border_color(tint.border)
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
        };

        div()
            .p_2()
            .rounded(design::radius::SM)
            .bg(design::surface::SUBSURFACE)
            .border(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("Preset:"),
                    )
                    .children(choices.into_iter().enumerate().map(|(idx, (name, label))| {
                        let is_active = name == active_name;
                        let b = Button::new(SharedString::from(format!("sc-preset-pick-{idx}")))
                            .xsmall()
                            .label(label);
                        let b = if is_active { b.primary() } else { b.outline() };
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if !is_active {
                                this.request_shortcut_preset_action(
                                    ShortcutPresetAction::SwitchTo(name.clone()),
                                    cx,
                                );
                            }
                        }))
                    }))
                    .when(modified, |el| {
                        el.child(
                            div()
                                .id("sc-preset-modified")
                                .px_2()
                                .py(px(1.0))
                                .rounded(design::radius::PILL)
                                .bg(design::banner::WARNING.bg)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(design::banner::WARNING.fg)
                                .tooltip(design::tooltip("The shortcuts differ from the saved preset."))
                                .child("Modified"),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("sc-preset-save")
                            .outline()
                            .xsmall()
                            .label("Save")
                            .disabled(built_in_active || !modified)
                            .tooltip(if built_in_active {
                                "The built-in preset cannot be changed. Use Save As."
                            } else {
                                "Save the changes to this preset."
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_shortcut_preset_prompts();
                                let mut lib = this.shortcut_library();
                                let Some(name) = lib.active_name().map(str::to_string) else {
                                    return;
                                };
                                this.shortcut_notice = Some(match lib.save(&name) {
                                    Ok(saved) => format!("Saved “{saved}”."),
                                    Err(err) => err,
                                });
                                this.commit(cx);
                            })),
                    )
                    .child(
                        Button::new("sc-preset-save-as")
                            .outline()
                            .xsmall()
                            .label("Save As…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_shortcut_name_prompt(ShortcutNamePrompt::SaveAs, window, cx);
                            })),
                    )
                    .child(
                        Button::new("sc-preset-rename")
                            .ghost()
                            .xsmall()
                            .label("Rename…")
                            .disabled(built_in_active)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_shortcut_name_prompt(ShortcutNamePrompt::Rename, window, cx);
                            })),
                    )
                    .child(
                        Button::new("sc-preset-delete")
                            .ghost()
                            .xsmall()
                            .label("Delete…")
                            .disabled(built_in_active)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_shortcut_preset_prompts();
                                this.confirm_delete_shortcut_preset = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("sc-preset-revert")
                            .ghost()
                            .xsmall()
                            .label("Revert to Saved Preset")
                            .disabled(!modified)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = this.shortcut_library().active_name().map(str::to_string);
                                this.request_shortcut_preset_action(
                                    ShortcutPresetAction::SwitchTo(name),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("sc-preset-defaults")
                            .ghost()
                            .xsmall()
                            .label("Restore Defaults")
                            .disabled(built_in_active && !modified)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request_shortcut_preset_action(
                                    ShortcutPresetAction::SwitchTo(None),
                                    cx,
                                );
                            })),
                    ),
            )
            .when_some(self.shortcut_name_prompt, |el, prompt| {
                let (title, confirm) = match prompt {
                    ShortcutNamePrompt::SaveAs => ("Save the current shortcuts as a new preset:", "Save"),
                    ShortcutNamePrompt::Rename => ("Enter a new name for this preset:", "Rename"),
                };
                el.child(
                    banner(design::banner::INFO)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(design::banner::INFO.fg).child(title))
                                .child(
                                    div()
                                        .w(px(220.0))
                                        .child(Input::new(&self.shortcut_preset_name_input).xsmall()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sc-preset-name-ok")
                                        .primary()
                                        .xsmall()
                                        .label(confirm)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_shortcut_name_prompt(cx);
                                        })),
                                )
                                .child(
                                    Button::new("sc-preset-name-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.shortcut_name_prompt = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(self.pending_shortcut_discard.is_some(), |el| {
                el.child(
                    banner(design::banner::WARNING)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .text_xs()
                                .text_color(design::banner::WARNING.fg)
                                .child(format!("Discard the changes to “{active_title}”?"))
                                .child(
                                    "Your current shortcuts have not been saved to a preset. Use Save As to keep them.",
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sc-preset-discard")
                                        .danger()
                                        .xsmall()
                                        .label("Discard Changes")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(action) = this.pending_shortcut_discard.take() {
                                                this.perform_shortcut_preset_action(action, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("sc-preset-discard-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pending_shortcut_discard = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(self.confirm_delete_shortcut_preset, |el| {
                el.child(
                    banner(design::banner::DANGER)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .text_xs()
                                .text_color(design::banner::DANGER.fg)
                                .child(format!("Delete the preset “{active_title}”?"))
                                .child(
                                    "The current shortcuts stay as they are. Exported copies of the preset are not affected.",
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sc-preset-delete-ok")
                                        .danger()
                                        .xsmall()
                                        .label("Delete Preset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete_shortcut_preset = false;
                                            if let Some(name) = this.shortcut_library().delete_active() {
                                                this.shortcut_notice = Some(format!(
                                                    "Deleted “{name}”. Your current shortcuts are unchanged."
                                                ));
                                            }
                                            this.commit(cx);
                                        })),
                                )
                                .child(
                                    Button::new("sc-preset-delete-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete_shortcut_preset = false;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_shortcuts_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();

        let sc_query = self.shortcut_search_query.trim().to_ascii_lowercase();
        let commands: Vec<ShortcutCommand> = ShortcutCommand::ALL
            .iter()
            .copied()
            .filter(|cmd| {
                self.shortcut_scope_filter
                    .is_none_or(|scope| cmd.scope() == scope)
                    && self
                        .shortcut_category_filter
                        .is_none_or(|category| cmd.category() == category)
                    && (!self.shortcut_customized_only || self.settings.shortcuts.is_customized(*cmd))
                    && (sc_query.is_empty()
                        || cmd.label().to_ascii_lowercase().contains(&sc_query)
                        || cmd.scope().label().to_ascii_lowercase().contains(&sc_query)
                        || cmd.category().label().to_ascii_lowercase().contains(&sc_query)
                        || self
                            .settings
                            .shortcuts
                            .binding_for(*cmd)
                            .display_label()
                            .to_ascii_lowercase()
                            .contains(&sc_query))
            })
            .collect();

        let scope_categories: Vec<amc_core::ShortcutCategory> = amc_core::ShortcutCategory::ALL
            .iter()
            .copied()
            .filter(|category| {
                ShortcutCommand::ALL.iter().any(|cmd| {
                    cmd.category() == *category
                        && self.shortcut_scope_filter.is_none_or(|scope| cmd.scope() == scope)
                })
            })
            .collect();

        self.section_box(
            "Keyboard Shortcuts",
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.render_shortcut_preset_bar(cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child({
                                    let b = Button::new("sc-scope-all").xsmall().label("All");
                                    let b = if self.shortcut_scope_filter.is_none() {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcut_scope_filter = None;
                                        this.shortcut_category_filter = None;
                                        cx.notify();
                                    }))
                                })
                                .children(ShortcutScope::ALL.iter().copied().map(|scope| {
                                    let b = Button::new(SharedString::from(format!(
                                        "sc-scope-{scope:?}"
                                    )))
                                    .xsmall()
                                    .label(scope.label());
                                    let b = if self.shortcut_scope_filter == Some(scope) {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.shortcut_scope_filter = Some(scope);
                                        this.shortcut_category_filter = None;
                                        cx.notify();
                                    }))
                                }))
                                .child({
                                    let b = Button::new("sc-filter-custom").xsmall().label("Customized");
                                    let b = if self.shortcut_customized_only {
                                        b.primary()
                                    } else {
                                        b.ghost()
                                    };
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcut_customized_only = !this.shortcut_customized_only;
                                        cx.notify();
                                    }))
                                })
                                .child(
                                    div()
                                        .w(px(190.0))
                                        .ml_2()
                                        .child(Input::new(&self.shortcut_search_input).xsmall()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("sc-builtin-ref")
                                        .outline()
                                        .xsmall()
                                        .label("Built-in Reference…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_builtin_shortcuts = true;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("sc-import")
                                        .outline()
                                        .xsmall()
                                        .label("Import .amckeys…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.import_amckeys_dialog(cx);
                                        })),
                                )
                                .child(
                                    Button::new("sc-export")
                                        .outline()
                                        .xsmall()
                                        .label("Export .amckeys…")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_amckeys_dialog(cx);
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).mr_1().child("Category:"))
                        .child({
                            let b = Button::new("sc-cat-all").xsmall().label("All Categories");
                            let b = if self.shortcut_category_filter.is_none() {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.shortcut_category_filter = None;
                                cx.notify();
                            }))
                        })
                        .children(scope_categories.into_iter().map(|category| {
                            let b = Button::new(SharedString::from(format!("sc-cat-{category:?}")))
                                .xsmall()
                                .label(category.label());
                            let b = if self.shortcut_category_filter == Some(category) {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.shortcut_category_filter = Some(category);
                                cx.notify();
                            }))
                        })),
                )
                .when_some(self.recording_command, |el, cmd| {
                    let slot_label = match self.recording_slot {
                        ShortcutSlot::Primary => "primary",
                        ShortcutSlot::Secondary => "secondary",
                    };
                    el.child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(design::radius::SM)
                            .bg(design::banner::WARNING.bg)
                            .border(design::HAIRLINE)
                            .border_color(design::banner::WARNING.border)
                            .text_xs()
                            .text_color(design::banner::WARNING.fg)
                            .child(format!(
                                "Recording {slot_label} shortcut for '{}' ({}) — press any key combination, click a keycap, or press Esc to cancel.",
                                cmd.label(),
                                cmd.scope().label()
                            )),
                    )
                })
                .when_some(
                    self.shortcut_conflict.clone(),
                    |el, (target_cmd, target_slot, conflict_cmd, binding)| {
                        let prev_binding = match target_slot {
                            ShortcutSlot::Primary => Some(self.settings.shortcuts.binding_for(target_cmd)),
                            ShortcutSlot::Secondary => {
                                self.settings.shortcuts.secondary_binding_for(target_cmd)
                            }
                        };
                        el.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded(design::radius::SM)
                                .bg(design::banner::WARNING.bg)
                                .border(design::HAIRLINE)
                                .border_color(design::banner::WARNING.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(design::banner::WARNING.fg)
                                        .child(format!(
                                            "{} is bound to '{}'. Swap bindings with '{}'?",
                                            binding.display_label(),
                                            conflict_cmd.label(),
                                            target_cmd.label(),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            Button::new("sc-conflict-reassign")
                                                .primary()
                                                .xsmall()
                                                .label("Reassign & Swap")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let lbl = binding.display_label();
                                                    // Clear or swap whichever slot on conflict_cmd held `binding`
                                                    if this.settings.shortcuts.secondary_binding_for(conflict_cmd).as_ref() == Some(&binding) {
                                                        this.settings.shortcuts.set_secondary_binding(conflict_cmd, prev_binding.clone());
                                                    } else if let Some(prev) = prev_binding.clone() {
                                                        this.settings.shortcuts.set_binding(conflict_cmd, prev);
                                                    } else {
                                                        this.settings.shortcuts.reset_command(conflict_cmd);
                                                    }
                                                    this.settings.shortcuts.set_binding_slot(
                                                        target_cmd,
                                                        target_slot,
                                                        binding.clone(),
                                                    );
                                                    this.shortcut_conflict = None;
                                                    this.shortcut_notice = Some(format!(
                                                        "Reassigned {lbl} to '{}' (swapped with '{}').",
                                                        target_cmd.label(),
                                                        conflict_cmd.label(),
                                                    ));
                                                    this.commit(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("sc-conflict-dismiss")
                                                .ghost()
                                                .xsmall()
                                                .label("Dismiss")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.shortcut_conflict = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                    },
                )
                .when_some(self.shortcut_notice.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(rgb(0x93c5fd)).child(msg))
                })
                .child(self.render_shortcut_keyboard(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(commands.into_iter().map(|cmd| {
                            let binding = self.settings.shortcuts.binding_for(cmd);
                            let sec_binding = self.settings.shortcuts.secondary_binding_for(cmd);
                            let is_rec_primary = self.recording_command == Some(cmd)
                                && self.recording_slot == ShortcutSlot::Primary;
                            let is_rec_secondary = self.recording_command == Some(cmd)
                                && self.recording_slot == ShortcutSlot::Secondary;
                            let is_rec = is_rec_primary || is_rec_secondary;
                            let is_custom = self.settings.shortcuts.is_customized(cmd);
                            let drag_label = cmd.label();
                            div()
                                .id(SharedString::from(format!("sc-row-{cmd:?}")))
                                .px_2p5()
                                .py_1p5()
                                .rounded(design::radius::SM)
                                .bg(if is_rec {
                                    design::banner::WARNING.bg
                                } else {
                                    design::surface::SUBSURFACE
                                })
                                .border(design::HAIRLINE)
                                .border_color(if is_rec {
                                    Hsla::from(design::banner::WARNING.border)
                                } else {
                                    Hsla::from(design::ring::SUBTLE)
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .on_drag(DraggedShortcutCommand(cmd), move |_, _, _, cx| {
                                    cx.new(|_| DragShortcutPill(drag_label))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child("⋮⋮"),
                                        )
                                        .child(div().text_xs().text_color(fg).child(cmd.label()))
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::PILL_NEUTRAL)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(cmd.scope().label()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        // Primary slot badge + record
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::CARD_HOVER)
                                                .border(design::HAIRLINE)
                                                .border_color(if is_custom {
                                                    Hsla::from(design::ring::SELECTED)
                                                } else {
                                                    Hsla::from(design::ring::DEFAULT)
                                                })
                                                .text_xs()
                                                .font_family(mono.clone())
                                                .text_color(if is_rec_primary {
                                                    Hsla::from(rgb(0xfcd34d))
                                                } else {
                                                    fg
                                                })
                                                .child(if is_rec_primary {
                                                    "Press keys…".to_string()
                                                } else {
                                                    binding.display_label()
                                                }),
                                        )
                                        .child({
                                            let b = Button::new(SharedString::from(format!(
                                                "sc-rec-{cmd:?}"
                                            )))
                                            .xsmall()
                                            .label(if is_rec_primary { "Cancel" } else { "1" });
                                            let b =
                                                if is_rec_primary { b.primary() } else { b.outline() };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                if this.recording_command == Some(cmd)
                                                    && this.recording_slot == ShortcutSlot::Primary
                                                {
                                                    this.recording_command = None;
                                                } else {
                                                    this.recording_command = Some(cmd);
                                                    this.recording_slot = ShortcutSlot::Primary;
                                                    this.focus_handle.focus(window, cx);
                                                }
                                                cx.notify();
                                            }))
                                        })
                                        // Secondary slot badge + record + clear
                                        .when(sec_binding.is_some() || is_rec_secondary, |el| {
                                            el.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(design::radius::XS)
                                                    .bg(design::surface::SUBSURFACE)
                                                    .border(design::HAIRLINE)
                                                    .border_color(Hsla::from(design::ring::DEFAULT))
                                                    .text_xs()
                                                    .font_family(mono.clone())
                                                    .text_color(if is_rec_secondary {
                                                        Hsla::from(rgb(0xfcd34d))
                                                    } else {
                                                        muted
                                                    })
                                                    .child(if is_rec_secondary {
                                                        "Press 2nd…".to_string()
                                                    } else {
                                                        sec_binding
                                                            .as_ref()
                                                            .map(KeyBinding::display_label)
                                                            .unwrap_or_default()
                                                    }),
                                            )
                                        })
                                        .child({
                                            let b = Button::new(SharedString::from(format!(
                                                "sc-rec2-{cmd:?}"
                                            )))
                                            .xsmall()
                                            .label(if is_rec_secondary {
                                                "Cancel"
                                            } else if sec_binding.is_some() {
                                                "2"
                                            } else {
                                                "+2"
                                            });
                                            let b = if is_rec_secondary {
                                                b.primary()
                                            } else {
                                                b.ghost()
                                            };
                                            b.on_click(cx.listener(move |this, _, window, cx| {
                                                if this.recording_command == Some(cmd)
                                                    && this.recording_slot
                                                        == ShortcutSlot::Secondary
                                                {
                                                    this.recording_command = None;
                                                } else {
                                                    this.recording_command = Some(cmd);
                                                    this.recording_slot = ShortcutSlot::Secondary;
                                                    this.focus_handle.focus(window, cx);
                                                }
                                                cx.notify();
                                            }))
                                        })
                                        .when(sec_binding.is_some(), |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-clr2-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("×")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings
                                                        .shortcuts
                                                        .set_secondary_binding(cmd, None);
                                                    this.shortcut_notice = Some(format!(
                                                        "Cleared secondary binding for '{}'.",
                                                        cmd.label()
                                                    ));
                                                    this.commit(cx);
                                                })),
                                            )
                                        })
                                        .when(is_custom, |el| {
                                            el.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-rst-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Reset")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.shortcuts.reset_command(cmd);
                                                    this.shortcut_notice = Some(format!(
                                                        "Reset '{}' to default.",
                                                        cmd.label()
                                                    ));
                                                    this.commit(cx);
                                                })),
                                            )
                                        }),
                                )
                        })),
                )
                .into_any_element(),
            cx,
        )
    }

    /// Interactive on-screen visual keyboard map showing bound shortcuts for the active modifier
    /// layer & scope (ported from Swift 4.8 `ShortcutKeyboardView.swift`).
    pub(super) fn render_shortcut_keyboard(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let mono = cx.theme().mono_font_family.clone();

        let p = self.kb_mod_primary;
        let a = self.kb_mod_alt;
        let s = self.kb_mod_shift;

        let active_scopes: Vec<ShortcutScope> = match self.shortcut_scope_filter {
            Some(sc) => vec![sc],
            None => ShortcutScope::ALL.to_vec(),
        };

        let lookup_key = |key_id: &str| -> Vec<(ShortcutCommand, ShortcutSlot, bool)> {
            self.settings
                .shortcuts
                .commands_for_key(&active_scopes, key_id, p, a, s)
        };

        const ROWS: &[&[(&str, &str, f32)]] = &[
            &[
                ("escape", "Esc", 42.0),
                ("f1", "F1", 36.0),
                ("f2", "F2", 36.0),
                ("f3", "F3", 36.0),
                ("f4", "F4", 36.0),
                ("f5", "F5", 36.0),
                ("f6", "F6", 36.0),
                ("f7", "F7", 36.0),
                ("f8", "F8", 36.0),
                ("f9", "F9", 36.0),
                ("f10", "F10", 38.0),
                ("f11", "F11", 38.0),
                ("f12", "F12", 38.0),
            ],
            &[
                ("1", "1", 38.0),
                ("2", "2", 38.0),
                ("3", "3", 38.0),
                ("4", "4", 38.0),
                ("5", "5", 38.0),
                ("6", "6", 38.0),
                ("7", "7", 38.0),
                ("8", "8", 38.0),
                ("9", "9", 38.0),
                ("0", "0", 38.0),
                ("-", "-", 38.0),
                ("=", "=", 38.0),
                ("backspace", "⌫", 52.0),
            ],
            &[
                ("tab", "Tab", 46.0),
                ("q", "Q", 38.0),
                ("w", "W", 38.0),
                ("e", "E", 38.0),
                ("r", "R", 38.0),
                ("t", "T", 38.0),
                ("y", "Y", 38.0),
                ("u", "U", 38.0),
                ("i", "I", 38.0),
                ("o", "O", 38.0),
                ("p", "P", 38.0),
                ("[", "[", 38.0),
                ("]", "]", 38.0),
                ("delete", "Del", 44.0),
            ],
            &[
                ("a", "A", 40.0),
                ("s", "S", 40.0),
                ("d", "D", 40.0),
                ("f", "F", 40.0),
                ("g", "G", 40.0),
                ("h", "H", 40.0),
                ("j", "J", 40.0),
                ("k", "K", 40.0),
                ("l", "L", 40.0),
                (";", ";", 40.0),
                ("'", "'", 40.0),
                ("enter", "↵", 58.0),
            ],
            &[
                ("z", "Z", 40.0),
                ("x", "X", 40.0),
                ("c", "C", 40.0),
                ("v", "V", 40.0),
                ("b", "B", 40.0),
                ("n", "N", 40.0),
                ("m", "M", 40.0),
                (",", ",", 40.0),
                (".", ".", 40.0),
                ("/", "/", 40.0),
                ("home", "Home", 44.0),
                ("end", "End", 44.0),
            ],
            &[
                ("space", "Space", 190.0),
                ("left", "←", 42.0),
                ("down", "↓", 42.0),
                ("up", "↑", 42.0),
                ("right", "→", 42.0),
                ("pageup", "PgUp", 46.0),
                ("pagedown", "PgDn", 46.0),
            ],
        ];

        let primary_label = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };

        div()
            .p_3()
            .rounded(px(8.0))
            .bg(design::surface::WELL)
            .border(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .shadow(design::shadow::well_inset())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Keyboard Map Layer:"),
                            )
                            .child({
                                let b = Button::new("sc-kb-mod-p").xsmall().label(primary_label);
                                let b = if p { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_primary = !this.kb_mod_primary;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let b = Button::new("sc-kb-mod-a").xsmall().label("Alt");
                                let b = if a { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_alt = !this.kb_mod_alt;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let b = Button::new("sc-kb-mod-s").xsmall().label("Shift");
                                let b = if s { b.primary() } else { b.outline() };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.kb_mod_shift = !this.kb_mod_shift;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        if self.recording_command.is_some() {
                            "Click any keycap to assign with active modifiers"
                        } else {
                            "Highlighted keys are bound · Click to inspect · Drag command onto keycap"
                        },
                    )),
            )
            .children(ROWS.iter().enumerate().map(|(row_idx, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(row.iter().enumerate().map(|(col_idx, &(key_id, legend, w))| {
                        let hits = lookup_key(key_id);
                        let is_bound = !hits.is_empty();
                        let is_custom = hits.iter().any(|(_, _, custom)| *custom);
                        let is_inspected = self.inspected_key.as_ref().is_some_and(|k| {
                            k.key == key_id && k.primary == p && k.alt == a && k.shift == s
                        });
                        let is_rec_target = self.recording_command.is_some();
                        let bg = if is_inspected {
                            rgb(0x1d4ed8)
                        } else if is_bound {
                            if is_custom {
                                rgb(0x16324f)
                            } else {
                                rgb(0x1e2b45)
                            }
                        } else {
                            rgb(0x171a22)
                        };
                        let cap_border = if is_inspected {
                            Hsla::from(rgb(0x60a5fa))
                        } else if is_custom {
                            Hsla::from(rgb(0x38bdf8))
                        } else if is_bound {
                            Hsla::from(rgb(0x3b82f6))
                        } else if is_rec_target {
                            Hsla::from(rgba(0xf59e0b66))
                        } else {
                            border
                        };
                        let micro = hits.first().map(|(cmd, _, _)| {
                            let short: String = cmd.label().chars().take(5).collect();
                            if hits.len() > 1 {
                                format!("{short}+{}", hits.len() - 1)
                            } else {
                                short
                            }
                        });
                        let key_owned = key_id.to_string();
                        let key_for_drop = key_id.to_string();

                        div()
                            .id(SharedString::from(format!("kb-cap-{row_idx}-{col_idx}")))
                            .w(px(w))
                            .h(px(34.0))
                            .px_1()
                            .rounded(px(5.0))
                            .bg(bg)
                            .border_1()
                            .border_color(cap_border)
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .on_drop(cx.listener(move |this, dragged: &DraggedShortcutCommand, _, cx| {
                                let binding = KeyBinding::new(
                                    &key_for_drop,
                                    this.kb_mod_primary,
                                    this.kb_mod_alt,
                                    this.kb_mod_shift,
                                );
                                this.inspected_key = Some(binding.clone());
                                this.apply_shortcut_assignment(
                                    dragged.0,
                                    ShortcutSlot::Primary,
                                    binding,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .font_weight(if is_bound || is_inspected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_bound || is_inspected { fg } else { muted })
                                    .child(legend),
                            )
                            .when_some(micro, |el, m| {
                                el.child(
                                    div()
                                        .text_size(px(8.0))
                                        .text_color(rgb(0x93c5fd))
                                        .overflow_hidden()
                                        .child(m),
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    let binding = KeyBinding::new(
                                        &key_owned,
                                        this.kb_mod_primary,
                                        this.kb_mod_alt,
                                        this.kb_mod_shift,
                                    );
                                    this.inspected_key = Some(binding.clone());
                                    if let Some(cmd) = this.recording_command {
                                        let slot = this.recording_slot;
                                        this.apply_shortcut_assignment(cmd, slot, binding, cx);
                                    } else {
                                        let scopes: Vec<ShortcutScope> =
                                            match this.shortcut_scope_filter {
                                                Some(sc) => vec![sc],
                                                None => ShortcutScope::ALL.to_vec(),
                                            };
                                        let matches = this.settings.shortcuts.commands_for_key(
                                            &scopes,
                                            &key_owned,
                                            this.kb_mod_primary,
                                            this.kb_mod_alt,
                                            this.kb_mod_shift,
                                        );
                                        let disp = binding.display_label();
                                        this.shortcut_notice = Some(if matches.is_empty() {
                                            format!("{disp} is unbound in the selected scope.")
                                        } else {
                                            let summary: Vec<String> = matches
                                                .iter()
                                                .map(|(cmd, slot, _)| {
                                                    let tag = match slot {
                                                        ShortcutSlot::Primary => "",
                                                        ShortcutSlot::Secondary => " [2nd]",
                                                    };
                                                    format!(
                                                        "{}{} ({})",
                                                        cmd.label(),
                                                        tag,
                                                        cmd.scope().label()
                                                    )
                                                })
                                                .collect();
                                            format!("{disp} → {}", summary.join(" · "))
                                        });
                                        cx.notify();
                                    }
                                }),
                            )
                    }))
            }))
            // Key Details Inspector Panel (Swift `ShortcutKeyboardView` Key Details parity)
            .when_some(self.inspected_key.clone(), |el, key_b| {
                let all_hits = self.settings.shortcuts.commands_for_key(
                    ShortcutScope::ALL,
                    &key_b.key,
                    key_b.primary,
                    key_b.alt,
                    key_b.shift,
                );
                el.child(
                    div()
                        .mt_2()
                        .p_2p5()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SELECTED)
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
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg)
                                                .child(format!(
                                                    "Key Details: {}",
                                                    key_b.display_label()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!("{} binding(s) across all scopes", all_hits.len())),
                                        ),
                                )
                                .child(
                                    Button::new("sc-key-details-close")
                                        .ghost()
                                        .xsmall()
                                        .label("Close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.inspected_key = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(all_hits.is_empty(), |inner| {
                            inner.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("No commands bound to this key. Drag any command row onto this keycap or click Record (1 / +2) to assign."),
                            )
                        })
                        .children(all_hits.into_iter().map(|(cmd, slot, is_custom)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(div().text_xs().text_color(fg).child(cmd.label()))
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::PILL_NEUTRAL)
                                                .text_xs()
                                                .text_color(muted)
                                                .child(cmd.scope().label()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(match slot {
                                                    ShortcutSlot::Primary => "Primary",
                                                    ShortcutSlot::Secondary => "Secondary",
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(slot == ShortcutSlot::Secondary, |b| {
                                            b.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-kd-clr2-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Clear 2nd")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings
                                                        .shortcuts
                                                        .set_secondary_binding(cmd, None);
                                                    this.commit(cx);
                                                })),
                                            )
                                        })
                                        .when(is_custom, |b| {
                                            b.child(
                                                Button::new(SharedString::from(format!(
                                                    "sc-kd-rst-{cmd:?}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .label("Reset")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.shortcuts.reset_command(cmd);
                                                    this.commit(cx);
                                                })),
                                            )
                                        }),
                                )
                        })),
                )
            })
            .into_any_element()
    }

}
