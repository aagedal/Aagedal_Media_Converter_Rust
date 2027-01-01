use crate::design;
use crate::icons::{AmcIcon, icon};
use amc_core::{
    CameraCardKind, CardClipEntry, CardGroupingMode, ExportPreset, MergeClip, MergeCompatibility,
    MergeMode, PresetOptions, StreamCopyContainer, TrimPlan, format_duration, preview_card_output_names,
    propose_card_groups, validate_card_name,
};
use amc_media::{
    CancelFlag, MediaBinaries, MountedCardVolume, detect_mounted_camera_cards, prepare_p2_shot,
    probe_card_entries, probe_file, scan_camera_card,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum CameraCardEvent {
    OpenInTimeline {
        clips: Vec<MergeClip>,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        conformance_ref_idx: Option<usize>,
    },
    ImportAsGroups {
        /// `(group_name, clip_paths, per_group_concat_enabled)`
        groups: Vec<(String, Vec<PathBuf>, bool)>,
        preset: ExportPreset,
        stream_copy_container: Option<StreamCopyContainer>,
        upload_enabled: bool,
        upload_profile_id: Option<Uuid>,
        auto_encode: bool,
    },
    OpenUploadSettings,
    ImportToQueue {
        paths: Vec<PathBuf>,
        preset: ExportPreset,
        stream_copy_container: Option<StreamCopyContainer>,
        upload_enabled: bool,
        upload_profile_id: Option<Uuid>,
        auto_encode: bool,
    },
    Close,
    /// The Stream Copy container picker changed; it is shared with the preset setting.
    StreamCopyContainerChanged(StreamCopyContainer),
    /// Force Merge: queue one merge group that conforms its clips to the clip at
    /// `reference_index` (Swift `performCameraCardForceMerge`).
    ImportConformanceGroup {
        name: String,
        paths: Vec<PathBuf>,
        reference_index: usize,
        preset: ExportPreset,
        stream_copy_container: Option<StreamCopyContainer>,
        upload_enabled: bool,
        upload_profile_id: Option<Uuid>,
        auto_encode: bool,
    },
}

/// What happens to clips once their P2 shots are rewrapped.
enum CardDispatch {
    Timeline,
    Queue,
    ConformanceGroup { name: String, reference_index: usize },
}

const CARD_PRESETS: &[ExportPreset] = &[
    ExportPreset::StreamCopy,
    ExportPreset::H264,
    ExportPreset::H265,
    ExportPreset::Av1,
    ExportPreset::Av2,
    ExportPreset::Vp9,
    ExportPreset::ProRes,
    ExportPreset::DnxHr,
    ExportPreset::CineForm,
    ExportPreset::LosslessFfv1,
    ExportPreset::TvHevc,
    ExportPreset::TvAvcIntra,
    ExportPreset::XdcamHd422,
    ExportPreset::Proxy,
    ExportPreset::VideoLoop,
    ExportPreset::VideoLoopWithSound,
    ExportPreset::AudioOnly,
    ExportPreset::AnimatedStill,
    ExportPreset::ImageSequence,
    ExportPreset::Dcp,
    ExportPreset::Imf,
];

pub struct CameraCardImportView {
    binaries: MediaBinaries,
    card_root: Option<PathBuf>,
    folder_name: String,
    card_kind: CameraCardKind,
    removable: bool,
    entries: Vec<CardClipEntry>,

    master_name_input: Entity<InputState>,
    selected_preset: ExportPreset,
    stream_copy_container: StreamCopyContainer,
    /// Preset settings, used for the output-name preview's extension.
    preset_options: PresetOptions,
    grouping_mode: CardGroupingMode,
    /// Time zone recording days are grouped in, shown with the recording-day modes.
    time_zone_name: String,
    concat_enabled: bool,
    upload_enabled: bool,
    upload_profiles: Vec<(Uuid, String)>,
    selected_upload_profile_id: Option<Uuid>,
    auto_encode_enabled: bool,

    is_scanning: bool,
    scan_generation: u64,
    mounted_cards: Vec<MountedCardVolume>,
    is_refreshing_volumes: bool,
    is_preparing_p2: bool,
    p2_progress: f32,
    p2_status: Option<String>,
    cancel_flag: Option<CancelFlag>,
    force_merge_group_idx: Option<usize>,
    force_merge_ref_idx: usize,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for CameraCardImportView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<CameraCardEvent> for CameraCardImportView {}

/// Source files of the saved session's queue items and group clips.
fn saved_session_source_paths(snap: &amc_core::LastSessionSnapshot) -> std::collections::HashSet<PathBuf> {
    snap.items
        .iter()
        .chain(snap.groups.iter().flat_map(|g| g.items.iter()))
        .map(|item| item.source_path.clone())
        .collect()
}

impl CameraCardImportView {
    pub fn new(binaries: MediaBinaries, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let master_name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Card_Master_Name");
            st.set_value("CameraCard", window, cx);
            st
        });
        let name_sub = cx.subscribe_in(&master_name_input, window, |_, _, ev, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                cx.notify();
            }
        });
        // Like Swift at launch: drop P2 rewraps no import has used for the retention period,
        // but keep the ones the saved session still uses, since their card may be gone. The
        // queue and its groups are still empty here; they come back from that session.
        let cache_dir = Self::p2_cache_dir();
        cx.background_executor()
            .spawn(async move {
                let in_use = amc_core::LastSessionSnapshot::load()
                    .map(|snap| saved_session_source_paths(&snap))
                    .unwrap_or_default();
                amc_media::camera_card::prune_p2_rewrap_cache(
                    &cache_dir,
                    std::time::SystemTime::now(),
                    amc_media::camera_card::P2_REWRAP_RETENTION,
                    &in_use,
                );
            })
            .detach();

        Self {
            binaries,
            card_root: None,
            folder_name: String::new(),
            card_kind: CameraCardKind::GenericFolder,
            removable: false,
            entries: Vec::new(),
            master_name_input,
            selected_preset: ExportPreset::StreamCopy,
            stream_copy_container: StreamCopyContainer::KeepCurrent,
            preset_options: PresetOptions::default(),
            grouping_mode: CardGroupingMode::SingleTimeline,
            time_zone_name: amc_media::camera_card::local_time_zone_name(),
            concat_enabled: true,
            upload_enabled: false,
            upload_profiles: Vec::new(),
            selected_upload_profile_id: None,
            auto_encode_enabled: false,
            is_scanning: false,
            scan_generation: 0,
            mounted_cards: Vec::new(),
            is_refreshing_volumes: false,
            is_preparing_p2: false,
            p2_progress: 0.0,
            p2_status: None,
            cancel_flag: None,
            force_merge_group_idx: None,
            force_merge_ref_idx: 0,
            notice: None,
            _subscriptions: vec![name_sub],
        }
    }

    pub fn sync_binaries(&mut self, binaries: MediaBinaries, cx: &mut Context<Self>) {
        self.binaries = binaries;
        cx.notify();
    }

    /// Syncs preset settings. The Stream Copy container picker mirrors the preset setting
    /// (Swift shares one `streamCopyContainer` value between both).
    pub fn sync_preset_options(&mut self, options: PresetOptions, cx: &mut Context<Self>) {
        self.stream_copy_container = options.stream_copy_container;
        self.preset_options = options;
        cx.notify();
    }

    pub fn refresh_mounted_cards(&mut self, cx: &mut Context<Self>) {
        if self.is_refreshing_volumes {
            return;
        }
        self.is_refreshing_volumes = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { detect_mounted_camera_cards() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.mounted_cards = detected;
                view.is_refreshing_volumes = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_upload_profiles(
        &mut self,
        profiles: Vec<(Uuid, String)>,
        active_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.upload_profiles = profiles;
        if self
            .selected_upload_profile_id
            .is_none_or(|id| !self.upload_profiles.iter().any(|(pid, _)| *pid == id))
        {
            self.selected_upload_profile_id = active_id
                .filter(|id| self.upload_profiles.iter().any(|(pid, _)| pid == id))
                .or_else(|| self.upload_profiles.first().map(|(pid, _)| *pid));
        }
        cx.notify();
    }

    pub fn pick_card_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_scanning || self.is_preparing_p2 {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Memory Card or Camera Folder")
                        .pick_folder()
                })
                .await;
            if let Some(folder) = picked {
                let _ = this.update_in(cx, |view, window, cx| {
                    view.scan_folder(folder, window, cx);
                });
            }
        })
        .detach();
    }

    pub fn scan_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder_name = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("CameraCard")
            .to_string();
        let default_master = folder_name.replace(['/', '\\', ':'], "_");
        self.master_name_input.update(cx, |input, cx| {
            input.set_value(default_master, window, cx);
        });

        self.card_root = Some(root.clone());
        self.folder_name = folder_name;
        self.entries.clear();
        self.scan_generation = self.scan_generation.wrapping_add(1);
        let scan_gen = self.scan_generation;
        self.is_scanning = true;
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        cx.spawn(async move |this, cx| {
            let (scan, entries) = cx
                .background_executor()
                .spawn(async move {
                    let scan = scan_camera_card(&root);
                    let entries = probe_card_entries(&scan, &binaries);
                    (scan, entries)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.scan_generation != scan_gen {
                    return;
                }
                view.card_kind = scan.kind;
                view.removable = scan.removable;
                view.entries = entries;
                view.is_scanning = false;
                if view.entries.is_empty() {
                    view.notice = Some(format!(
                        "No supported video clips found inside \"{}\".",
                        view.folder_name
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolved_master_name(&self, cx: &App) -> String {
        let raw = self.master_name_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            "CameraCard".to_string()
        } else {
            raw.replace(['/', '\\', ':'], "_")
        }
    }

    fn toggle_entry(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.selected = !e.selected;
            cx.notify();
        }
    }

    fn toggle_continues_previous(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.continues_previous = !e.continues_previous;
            cx.notify();
        }
    }

    fn select_all(&mut self, selected: bool, cx: &mut Context<Self>) {
        for e in &mut self.entries {
            e.selected = selected;
        }
        cx.notify();
    }

    /// Checks free space for the shots that still need rewrapping, off the main thread.
    /// Returns the message to show when there isn't enough.
    async fn check_p2_space(
        shots: Vec<amc_core::P2Shot>,
        cache_dir: &std::path::Path,
        binaries: &MediaBinaries,
        cx: &mut gpui::AsyncApp,
    ) -> Option<String> {
        if shots.is_empty() {
            return None;
        }
        let (cache_dir, binaries) = (cache_dir.to_path_buf(), binaries.clone());
        cx.background_executor()
            .spawn(async move {
                let refs: Vec<&amc_core::P2Shot> = shots.iter().collect();
                amc_media::camera_card::check_p2_rewrap_space(&refs, &cache_dir, &binaries)
                    .err()
                    .map(|e| e.to_string())
            })
            .await
    }

    pub(crate) fn p2_cache_dir() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg)
                .join("aagedal-media-converter")
                .join("p2-rewraps");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".cache")
                .join("aagedal-media-converter")
                .join("p2-rewraps");
        }
        std::env::temp_dir().join("amc-p2-rewraps")
    }

    fn open_clips_in_timeline(
        &mut self,
        group_clips: Vec<CardClipEntry>,
        group_name: String,
        compat: MergeCompatibility,
        cx: &mut Context<Self>,
    ) {
        self.open_clips_in_timeline_with_conformance(group_clips, group_name, compat, None, cx);
    }

    fn open_clips_in_timeline_with_conformance(
        &mut self,
        group_clips: Vec<CardClipEntry>,
        group_name: String,
        compat: MergeCompatibility,
        conformance_ref_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if group_clips.is_empty() || self.is_preparing_p2 {
            return;
        }
        let preset = self.selected_preset;
        let preferred_mode = if preset == ExportPreset::StreamCopy && compat.is_compatible() {
            MergeMode::StreamCopy
        } else {
            MergeMode::Reencode
        };
        let target_preset = if preset == ExportPreset::StreamCopy {
            ExportPreset::H264
        } else {
            preset
        };

        let needs_p2 = group_clips.iter().any(|c| c.p2_shot.is_some());
        if !needs_p2 {
            let merge_clips = group_clips
                .into_iter()
                .map(|c| c.to_merge_clip(c.source_path.clone()))
                .collect();
            cx.emit(CameraCardEvent::OpenInTimeline {
                clips: merge_clips,
                master_name: group_name,
                preset: target_preset,
                preferred_mode,
                conformance_ref_idx,
            });
            return;
        }

        self.prepare_and_dispatch(
            group_clips,
            CardDispatch::Timeline,
            group_name,
            target_preset,
            preferred_mode,
            conformance_ref_idx,
            cx,
        );
    }

    /// Auto-Split: regroups the card by format (Swift `performCameraCardAutoSplit`). The
    /// groups show for review before import, where Swift queues them at once.
    fn auto_split_by_format(&mut self, cx: &mut Context<Self>) {
        self.grouping_mode = CardGroupingMode::Format;
        self.force_merge_group_idx = None;
        self.notice = Some("Grouped clips that share a format, wherever they are on the card.".into());
        cx.notify();
    }

    /// Force Merge queues a conformance-merge group with the import's preset, upload and
    /// auto-encode choices, as Swift does, instead of only opening the timeline.
    fn queue_conformance_merge(
        &mut self,
        group_clips: Vec<CardClipEntry>,
        group_name: String,
        reference_index: usize,
        cx: &mut Context<Self>,
    ) {
        if group_clips.len() < 2 || self.is_preparing_p2 {
            return;
        }
        let reference_index = reference_index.min(group_clips.len() - 1);
        if group_clips.iter().any(|c| c.p2_shot.is_some()) {
            let preset = self.selected_preset;
            self.prepare_and_dispatch(
                group_clips,
                CardDispatch::ConformanceGroup {
                    name: group_name.clone(),
                    reference_index,
                },
                group_name,
                preset,
                MergeMode::Reencode,
                None,
                cx,
            );
            return;
        }
        let paths = group_clips.into_iter().map(|c| c.source_path).collect();
        self.emit_conformance_group(group_name, paths, reference_index, cx);
    }

    fn emit_conformance_group(
        &mut self,
        name: String,
        paths: Vec<PathBuf>,
        reference_index: usize,
        cx: &mut Context<Self>,
    ) {
        let preset = self.selected_preset;
        let upload_enabled = self.upload_enabled;
        cx.emit(CameraCardEvent::ImportConformanceGroup {
            name,
            paths,
            reference_index,
            preset,
            stream_copy_container: (preset == ExportPreset::StreamCopy)
                .then_some(self.stream_copy_container),
            upload_enabled,
            upload_profile_id: upload_enabled.then_some(self.selected_upload_profile_id).flatten(),
            auto_encode: self.auto_encode_enabled,
        });
    }

    fn import_groups_to_queue(&mut self, cx: &mut Context<Self>) {
        if self.is_preparing_p2 {
            return;
        }
        let raw_name = self.master_name_input.read(cx).value().to_string();
        let master_name = match validate_card_name(&raw_name) {
            Ok(valid) => valid,
            Err(err) => {
                self.notice = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let proposed = propose_card_groups(&self.entries, self.grouping_mode, &master_name);
        if proposed.is_empty() {
            self.notice = Some("Select at least one clip to import.".into());
            cx.notify();
            return;
        }
        if proposed.iter().any(|g| g.has_unmergeable_span) {
            self.notice = Some(
                "A marked spanned recording has incompatible or unprobed clips. Uncheck its continuation mark or use Force Merge in the Timeline Editor."
                    .into(),
            );
            cx.notify();
            return;
        }
        let preset = self.selected_preset;
        let want_concat = self.concat_enabled;
        let upload_enabled = self.upload_enabled;
        let upload_profile_id = upload_enabled.then_some(self.selected_upload_profile_id).flatten();
        let auto_encode = self.auto_encode_enabled;
        let sc_container = (preset == ExportPreset::StreamCopy).then_some(self.stream_copy_container);
        let needs_p2 = proposed
            .iter()
            .any(|g| g.clips.iter().any(|c| c.p2_shot.is_some()));

        if !needs_p2 {
            let groups = proposed
                .into_iter()
                .map(|g| {
                    // Disable concatenation automatically on incompatible/unknown groups
                    let group_concat = want_concat && g.compatibility.is_compatible();
                    let paths = g.clips.into_iter().map(|c| c.source_path).collect();
                    (g.label, paths, group_concat)
                })
                .collect();
            cx.emit(CameraCardEvent::ImportAsGroups {
                groups,
                preset,
                stream_copy_container: sc_container,
                upload_enabled,
                upload_profile_id,
                auto_encode,
            });
            return;
        }

        // Prepare P2 shots group-by-group before emitting ImportAsGroups
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel.clone());
        self.is_preparing_p2 = true;
        self.p2_progress = 0.0;
        self.p2_status = Some("Preparing Panasonic P2 clips for groups…".into());
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        let cache_dir = Self::p2_cache_dir();

        cx.spawn(async move |this, cx| {
            let total: usize = proposed.iter().map(|g| g.clips.len()).sum::<usize>().max(1);
            let mut done = 0usize;
            let mut out_groups: Vec<(String, Vec<PathBuf>, bool)> = Vec::new();
            let shots: Vec<_> = proposed
                .iter()
                .flat_map(|g| g.clips.iter().filter_map(|e| e.p2_shot.clone()))
                .collect();
            let mut err_msg: Option<String> = Self::check_p2_space(shots, &cache_dir, &binaries, cx).await;
            let proposed = if err_msg.is_some() { Vec::new() } else { proposed };

            'outer: for g in proposed {
                let group_concat = want_concat && g.compatibility.is_compatible();
                let mut paths = Vec::with_capacity(g.clips.len());
                for entry in g.clips {
                    let name = entry.display_name.clone();
                    let _ = this.update(cx, |view, cx| {
                        view.p2_progress = done as f32 / total as f32;
                        view.p2_status = Some(format!(
                            "Rewrapping P2 clip {}/{}: {name}",
                            done + 1,
                            total
                        ));
                        cx.notify();
                    });
                    let bins_bg = binaries.clone();
                    let cache_bg = cache_dir.clone();
                    let cancel_bg = cancel.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            if let Some(shot) = &entry.p2_shot {
                                prepare_p2_shot(shot, &cache_bg, &bins_bg, cancel_bg)
                            } else {
                                Ok(entry.source_path)
                            }
                        })
                        .await;
                    match res {
                        Ok(p) => {
                            paths.push(p);
                            done += 1;
                        }
                        Err(e) => {
                            err_msg = Some(e.to_string());
                            break 'outer;
                        }
                    }
                }
                out_groups.push((g.label, paths, group_concat));
            }

            let _ = this.update(cx, |view, cx| {
                view.is_preparing_p2 = false;
                view.cancel_flag = None;
                view.p2_status = None;
                if let Some(err) = err_msg {
                    view.notice = Some(err);
                } else {
                    cx.emit(CameraCardEvent::ImportAsGroups {
                        groups: out_groups,
                        preset,
                        stream_copy_container: sc_container,
                        upload_enabled,
                        upload_profile_id,
                        auto_encode,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_selected_to_queue(&mut self, cx: &mut Context<Self>) {
        if self.is_preparing_p2 {
            return;
        }
        let selected: Vec<CardClipEntry> = self
            .entries
            .iter()
            .filter(|e| e.selected)
            .cloned()
            .collect();
        if selected.is_empty() {
            self.notice = Some("Select at least one clip to import.".into());
            cx.notify();
            return;
        }

        let needs_p2 = selected.iter().any(|c| c.p2_shot.is_some());
        if !needs_p2 {
            let paths = selected.into_iter().map(|c| c.source_path).collect();
            cx.emit(CameraCardEvent::ImportToQueue {
                paths,
                preset: self.selected_preset,
                stream_copy_container: (self.selected_preset == ExportPreset::StreamCopy)
                    .then_some(self.stream_copy_container),
                upload_enabled: self.upload_enabled,
                upload_profile_id: self.selected_upload_profile_id,
                auto_encode: self.auto_encode_enabled,
            });
            return;
        }

        let master_name = self.resolved_master_name(cx);
        self.prepare_and_dispatch(
            selected,
            CardDispatch::Queue,
            master_name,
            self.selected_preset,
            MergeMode::StreamCopy,
            None,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_and_dispatch(
        &mut self,
        entries: Vec<CardClipEntry>,
        dispatch: CardDispatch,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        conformance_ref_idx: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel.clone());
        self.is_preparing_p2 = true;
        self.p2_progress = 0.0;
        self.p2_status = Some("Preparing Panasonic P2 OP-Atom clips…".into());
        self.notice = None;
        cx.notify();

        let binaries = self.binaries.clone();
        let cache_dir = Self::p2_cache_dir();

        cx.spawn(async move |this, cx| {
            let total = entries.len().max(1);
            let mut prepared_clips: Vec<MergeClip> = Vec::with_capacity(entries.len());
            let mut prepared_paths: Vec<PathBuf> = Vec::with_capacity(entries.len());
            let shots: Vec<_> = entries.iter().filter_map(|e| e.p2_shot.clone()).collect();
            let mut err_msg: Option<String> = Self::check_p2_space(shots, &cache_dir, &binaries, cx).await;
            let entries = if err_msg.is_some() { Vec::new() } else { entries };

            for (idx, entry) in entries.into_iter().enumerate() {
                let name = entry.display_name.clone();
                let _ = this.update(cx, |view, cx| {
                    view.p2_progress = idx as f32 / total as f32;
                    view.p2_status = Some(format!(
                        "Rewrapping P2 clip {}/{}: {name}",
                        idx + 1,
                        total
                    ));
                    cx.notify();
                });

                let bins_bg = binaries.clone();
                let cache_bg = cache_dir.clone();
                let cancel_bg = cancel.clone();

                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let resolved = if let Some(shot) = &entry.p2_shot {
                            prepare_p2_shot(shot, &cache_bg, &bins_bg, cancel_bg)?
                        } else {
                            entry.source_path.clone()
                        };
                        let meta = bins_bg
                            .ffprobe
                            .as_deref()
                            .and_then(|p| probe_file(p, &resolved).ok())
                            .or(entry.metadata);
                        Ok::<_, amc_media::CameraCardError>((
                            MergeClip::from_metadata(entry.id, resolved.clone(), TrimPlan::default(), meta.as_ref()),
                            resolved,
                        ))
                    })
                    .await;

                match res {
                    Ok((clip, path)) => {
                        prepared_clips.push(clip);
                        prepared_paths.push(path);
                    }
                    Err(e) => {
                        err_msg = Some(e.to_string());
                        break;
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                view.is_preparing_p2 = false;
                view.cancel_flag = None;
                view.p2_status = None;
                if let Some(err) = err_msg {
                    view.notice = Some(err);
                } else {
                    match dispatch {
                        CardDispatch::Timeline => cx.emit(CameraCardEvent::OpenInTimeline {
                            clips: prepared_clips,
                            master_name,
                            preset,
                            preferred_mode,
                            conformance_ref_idx,
                        }),
                        CardDispatch::Queue => cx.emit(CameraCardEvent::ImportToQueue {
                            paths: prepared_paths,
                            preset,
                            stream_copy_container: (preset == ExportPreset::StreamCopy)
                                .then_some(view.stream_copy_container),
                            upload_enabled: view.upload_enabled,
                            upload_profile_id: view.selected_upload_profile_id,
                            auto_encode: view.auto_encode_enabled,
                        }),
                        CardDispatch::ConformanceGroup { name, reference_index } => {
                            view.emit_conformance_group(name, prepared_paths, reference_index, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CameraCardImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let master_name = self.resolved_master_name(cx);
        let groups = propose_card_groups(&self.entries, self.grouping_mode, &master_name);
        let selected_count = self.entries.iter().filter(|e| e.selected).count();
        let total_dur: f64 = self
            .entries
            .iter()
            .filter(|e| e.selected)
            .map(|e| e.duration().unwrap_or(0.0))
            .sum();
        let busy = self.is_scanning || self.is_preparing_p2;

        let first_group = groups.first().cloned();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // ── TOP BAR ───────────────────────────────────────────────────────
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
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
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Memory Card Import"),
                                    )
                                    .when(self.card_root.is_some(), |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::PILL)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::chip::BLUE.border)
                                                .text_xs()
                                                .text_color(design::chip::BLUE.fg)
                                                .child(self.card_kind.label()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(if let Some(root) = &self.card_root {
                                        format!(
                                            "{}  ·  {selected_count}/{} clips selected  ·  Total {}",
                                            root.display(),
                                            self.entries.len(),
                                            format_duration(total_dur)
                                        )
                                    } else {
                                        "Select a Sony XAVC, Panasonic P2, DCIM, or cinema memory card folder".to_string()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("card-refresh-volumes")
                                    .ghost()
                                    .small()
                                    .disabled(self.is_refreshing_volumes || busy)
                                    .label(if self.is_refreshing_volumes {
                                        "Scanning Drives…"
                                    } else {
                                        "Refresh Drives"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_mounted_cards(cx);
                                    })),
                            )
                            .child(
                                Button::new("card-pick-folder")
                                    .outline()
                                    .small()
                                    .disabled(busy)
                                    .label("Choose Card Folder…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_card_folder(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("card-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(CameraCardEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Removable media advisory
            .when(self.removable, |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::INFO.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .text_xs()
                        .text_color(rgb(0xbfdbfe))
                        .child("ⓘ Removable media detected: editing directly from an SD/CFexpress/P2 card can be slower for long recordings. Copying the card to local storage first is recommended, or continue directly from the card."),
                )
            })
            // Notice banner
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(design::banner::WARNING.fg)
                        .child(msg),
                )
            })
            // P2 preparation progress banner
            .when(self.is_preparing_p2, |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_3()
                        .bg(design::banner::INFO.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::INFO.border)
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x93c5fd))
                                .child(self.p2_status.clone().unwrap_or_else(|| "Preparing P2 clips…".into())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(Progress::new("p2-prep-progress").value(self.p2_progress * 100.0)),
                        )
                        .child(
                            Button::new("p2-prep-cancel")
                                .danger()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(flag) = &this.cancel_flag {
                                        flag.store(true, Ordering::Relaxed);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
            // ── MAIN CONTENT ──────────────────────────────────────────────────
            .child(
                div()
                    .id("card-import-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(!self.mounted_cards.is_empty() && !self.is_scanning, |el| {
                        let cards = self.mounted_cards.clone();
                        let current_root = self.card_root.clone();
                        el.child(
                            div()
                                .w_full()
                                .p_3p5()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme_muted)
                                                .child(format!(
                                                    "DETECTED DRIVES & MEMORY CARDS ({})",
                                                    cards.len()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Click a card or volume to scan its clips"),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .children(cards.into_iter().enumerate().map(|(vidx, vol)| {
                                            let is_loaded = current_root
                                                .as_deref()
                                                .is_some_and(|r| r == vol.path.as_path());
                                            let vol_path = vol.path.clone();
                                            let badge = if vol.is_camera_card {
                                                vol.kind.label()
                                            } else {
                                                "Mounted Volume"
                                            };
                                            div()
                                                .id(("mounted-card-vol", vidx))
                                                .px_3()
                                                .py_2()
                                                .rounded(design::radius::MD)
                                                .bg(if is_loaded {
                                                    design::chip::BLUE.bg
                                                } else {
                                                    design::surface::SUBSURFACE
                                                })
                                                .border(design::HAIRLINE)
                                                .border_color(if is_loaded {
                                                    design::ring::SELECTED
                                                } else if vol.is_camera_card {
                                                    design::chip::SKY.border
                                                } else {
                                                    design::ring::SUBTLE
                                                })
                                                .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.scan_folder(vol_path.clone(), window, cx);
                                                }))
                                                .child(icon(
                                                    AmcIcon::SdCard,
                                                    15.0,
                                                    if vol.is_camera_card {
                                                        rgb(0x38bdf8)
                                                    } else {
                                                        rgb(0xa1a1aa)
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(1.0))
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(theme_fg)
                                                                .child(vol.name),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(if vol.is_camera_card {
                                                                    Hsla::from(rgb(0x7dd3fc))
                                                                } else {
                                                                    theme_muted
                                                                })
                                                                .child(badge),
                                                        ),
                                                )
                                        })),
                                ),
                        )
                    })
                    .when(self.card_root.is_none() && !self.is_scanning, |el| {
                        el.child(
                            div()
                                .w_full()
                                .py_12()
                                .rounded(px(14.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Import from Memory Card"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Supports Sony XAVC / XDCAM, Panasonic P2 (OP-Atom MXF auto-rewrap), DCIM, and nested camera folders."),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child("Tip: You can also drag & drop a camera card folder straight onto the app window."),
                                )
                                .child(
                                    Button::new("card-empty-pick")
                                        .primary()
                                        .small()
                                        .label("Select Memory Card Folder…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.pick_card_folder(window, cx);
                                        })),
                                ),
                        )
                    })
                    .when(self.is_scanning, |el| {
                        el.child(
                            div()
                                .w_full()
                                .p_6()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .text_sm()
                                .text_color(rgb(0x93c5fd))
                                .child(format!(
                                    "Scanning \"{}\" and probing clip metadata…",
                                    self.folder_name
                                )),
                        )
                    })
                    .when(!self.entries.is_empty() && !self.is_scanning, |el| {
                        let first_for_timeline = first_group.clone();
                        let raw_master = self.master_name_input.read(cx).value().to_string();
                        let name_validation = validate_card_name(&raw_master);
                        let name_valid = name_validation.is_ok();
                        let any_unmergeable_span = groups.iter().any(|g| g.has_unmergeable_span);
                        let is_videoloop = matches!(
                            self.selected_preset,
                            ExportPreset::VideoLoop | ExportPreset::VideoLoopWithSound
                        );
                        // The first clip decides the extension for Stream Copy's "Keep Current".
                        let sample_clip = self
                            .entries
                            .iter()
                            .find(|e| e.selected)
                            .or_else(|| self.entries.first())
                            .map(|e| e.source_path.clone());
                        let mut preview_opts = self.preset_options.clone();
                        preview_opts.stream_copy_container = self.stream_copy_container;
                        let preview_ext = self
                            .selected_preset
                            .output_extension(&preview_opts, sample_clip.as_deref());
                        let output_preview = preview_card_output_names(
                            &raw_master,
                            selected_count,
                            self.concat_enabled,
                            &preview_ext,
                        );
                        el.child(
                            // Import configuration panel
                            div()
                                .w_full()
                                .p_4()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_3()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Master Name:"),
                                        )
                                        .child(
                                            div()
                                                .w(px(260.0))
                                                .child(Input::new(&self.master_name_input).small()),
                                        )
                                        .child(
                                            Button::new("card-sel-all")
                                                .ghost()
                                                .xsmall()
                                                .label("Select All")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.select_all(true, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("card-sel-none")
                                                .ghost()
                                                .xsmall()
                                                .label("Deselect All")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.select_all(false, cx);
                                                })),
                                        ),
                                )
                                // Live output filename preview or validation error
                                .child(
                                    div()
                                        .pl(px(117.0))
                                        .text_xs()
                                        .text_color(if name_valid {
                                            theme_muted
                                        } else {
                                            Hsla::from(rgb(0xf87171))
                                        })
                                        .child(match name_validation {
                                            Ok(_) => format!("Output preview: {output_preview}"),
                                            Err(err) => format!("⚠ {err}"),
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Export Preset:"),
                                        )
                                        .children(CARD_PRESETS.iter().copied().map(|p| {
                                            let active = self.selected_preset == p;
                                            let btn = Button::new(SharedString::from(format!(
                                                "cpreset-{p:?}"
                                            )))
                                            .xsmall()
                                            .label(p.display_name());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_preset = p;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                // Stream Copy Container picker (Swift CameraCardImportView)
                                .when(self.selected_preset == ExportPreset::StreamCopy, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(105.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Container:"),
                                            )
                                            .children(StreamCopyContainer::ALL.iter().copied().map(|c| {
                                                let active = self.stream_copy_container == c;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "card-sc-{c:?}"
                                                )))
                                                .xsmall()
                                                .label(c.label());
                                                let btn = if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.stream_copy_container = c;
                                                    this.preset_options.stream_copy_container = c;
                                                    cx.emit(CameraCardEvent::StreamCopyContainerChanged(c));
                                                    cx.notify();
                                                }))
                                            })),
                                    )
                                })
                                // VideoLoop warning banner with 1-click preset switch (Swift parity)
                                .when(is_videoloop, |el| {
                                    el.child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded(design::radius::SM)
                                            .bg(rgba(0xf59e0b1a))
                                            .border(design::HAIRLINE)
                                            .border_color(rgba(0xf59e0b55))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(0xfcd34d))
                                                    .child("VideoLoop is not recommended for camera card ingest."),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("card-use-avci")
                                                            .xsmall()
                                                            .outline()
                                                            .label("Use TV AVC-Intra")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.selected_preset = ExportPreset::TvAvcIntra;
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("card-use-prores")
                                                            .xsmall()
                                                            .outline()
                                                            .label("Use ProRes")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.selected_preset = ExportPreset::ProRes;
                                                                cx.notify();
                                                            })),
                                                    ),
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
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Grouping:"),
                                        )
                                        .children(CardGroupingMode::ALL.iter().copied().map(|m| {
                                            let active = self.grouping_mode == m;
                                            let btn = Button::new(SharedString::from(format!(
                                                "cgroup-{m:?}"
                                            )))
                                            .xsmall()
                                            .label(m.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.grouping_mode = m;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                // Time-zone note for recording-day grouping (Swift review sheet)
                                .when(
                                    matches!(
                                        self.grouping_mode,
                                        CardGroupingMode::RecordingDay
                                            | CardGroupingMode::RecordingDayAndGaps
                                    ),
                                    |el| {
                                        el.child(
                                            div()
                                                .pl(px(113.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child(format!(
                                                    "Dates use {}. Camera dates take precedence over container dates. Files without either date stay together in their own consecutive groups. Mark every segment that continues the recording above it before importing.",
                                                    self.time_zone_name
                                                )),
                                        )
                                    },
                                )
                                // Concat, Upload & Auto-Encode toggles (Swift CameraCardImportView)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Import Options:"),
                                        )
                                        .child({
                                            let btn = Button::new("card-opt-concat")
                                                .xsmall()
                                                .label(if self.concat_enabled {
                                                    "☑ Concatenate clips"
                                                } else {
                                                    "☐ Concatenate clips"
                                                });
                                            let btn = if self.concat_enabled { btn.primary() } else { btn.outline() };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.concat_enabled = !this.concat_enabled;
                                                cx.notify();
                                            }))
                                        })
                                        .child({
                                            let btn = Button::new("card-opt-upload")
                                                .xsmall()
                                                .label(if self.upload_enabled {
                                                    "☑ Upload after conversion"
                                                } else {
                                                    "☐ Upload after conversion"
                                                });
                                            let btn = if self.upload_enabled { btn.primary() } else { btn.outline() };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.upload_enabled = !this.upload_enabled;
                                                cx.notify();
                                            }))
                                        })
                                        .child({
                                            let btn = Button::new("card-opt-autoenc")
                                                .xsmall()
                                                .label(if self.auto_encode_enabled {
                                                    "☑ Start encoding after import"
                                                } else {
                                                    "☐ Start encoding after import"
                                                });
                                            let btn = if self.auto_encode_enabled { btn.primary() } else { btn.outline() };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.auto_encode_enabled = !this.auto_encode_enabled;
                                                cx.notify();
                                            }))
                                        }),
                                )
                                // Inline Upload Server Profile selector (Swift CameraCardImportView.serverPickerSection parity)
                                .when(self.upload_enabled, |el| {
                                    let profiles = self.upload_profiles.clone();
                                    let selected_pid = self.selected_upload_profile_id;
                                    el.child(
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(design::radius::SM)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Upload Server:"),
                                            )
                                            .when(profiles.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0xfcd34d))
                                                        .child("Using default active remote (no profiles configured)"),
                                                )
                                            })
                                            .children(profiles.into_iter().enumerate().map(|(pidx, (pid, pname))| {
                                                let active = selected_pid == Some(pid);
                                                let b = Button::new(("card-up-prof", pidx))
                                                    .xsmall()
                                                    .label(pname);
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_upload_profile_id = Some(pid);
                                                    cx.notify();
                                                }))
                                            }))
                                            .child(
                                                Button::new("card-up-settings")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Upload Settings…")
                                                    .on_click(cx.listener(|_, _, _, cx| {
                                                        cx.emit(CameraCardEvent::OpenUploadSettings);
                                                    })),
                                            ),
                                    )
                                })
                                // Unmergeable spanned recording guard banner
                                .when(any_unmergeable_span, |el| {
                                    el.child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded(design::radius::SM)
                                            .bg(rgba(0xf973161f))
                                            .border(design::HAIRLINE)
                                            .border_color(rgba(0xf9731666))
                                            .text_xs()
                                            .text_color(rgb(0xfdba74))
                                            .child("⚠ One or more clips marked \"Continues previous\" have mismatched or incomplete format metadata. Uncheck the span mark or use Force Merge in the Timeline Editor."),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .pt_2()
                                        .border_t(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child(format!(
                                                    "{} proposed group(s) from {selected_count} selected clip(s)",
                                                    groups.len()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    Button::new("card-import-queue-btn")
                                                        .ghost()
                                                        .small()
                                                        .disabled(selected_count == 0 || busy)
                                                        .label(format!("Import Individual ({selected_count})"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.import_selected_to_queue(cx);
                                                        })),
                                                )
                                                .when(
                                                    self.concat_enabled
                                                        && self.grouping_mode != CardGroupingMode::Format
                                                        && groups.iter().any(|g| {
                                                            matches!(
                                                                g.compatibility,
                                                                MergeCompatibility::Incompatible { .. }
                                                            )
                                                        }),
                                                    |row| {
                                                        row.child(
                                                            Button::new("card-auto-split-compat")
                                                                .outline()
                                                                .small()
                                                                .label("Auto-Split Groups")
                                                                .tooltip("Group clips that share a format, wherever they are on the card")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.auto_split_by_format(cx);
                                                                })),
                                                        )
                                                    },
                                                )
                                                .child(
                                                    Button::new("card-import-groups-btn")
                                                        .outline()
                                                        .small()
                                                        .disabled(
                                                            groups.is_empty()
                                                                || busy
                                                                || !name_valid
                                                                || any_unmergeable_span,
                                                        )
                                                        .label(format!(
                                                            "Import as {} Group(s)",
                                                            groups.len()
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.import_groups_to_queue(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("card-open-timeline-btn")
                                                        .primary()
                                                        .small()
                                                        .disabled(first_for_timeline.is_none() || busy)
                                                        .label("Open in Timeline Editor →")
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if let Some(g) = first_for_timeline.clone() {
                                                                this.open_clips_in_timeline(
                                                                    g.clips,
                                                                    g.label,
                                                                    g.compatibility,
                                                                    cx,
                                                                );
                                                            }
                                                        })),
                                                ),
                                        ),
                                ),
                        )
                        // Proposed groups list
                        .children(groups.into_iter().enumerate().map(|(gidx, group)| {
                            let (cbg, cfg, clabel) = match &group.compatibility {
                                MergeCompatibility::Compatible => (
                                    rgba(0x16a34a33),
                                    rgb(0x86efac),
                                    "✓ Stream Copy Compatible".to_string(),
                                ),
                                MergeCompatibility::Unknown => (
                                    rgba(0x3f3f4655),
                                    rgb(0xd4d4d8),
                                    "Compatibility Unverified".to_string(),
                                ),
                                MergeCompatibility::Incompatible { reasons } => (
                                    rgba(0xd9770633),
                                    rgb(0xfcd34d),
                                    format!("⚠ Re-encode needed ({})", reasons.join("; ")),
                                ),
                            };
                            let group_clips_for_btn = group.clips.clone();
                            let group_label_for_btn = group.label.clone();
                            let group_compat_for_btn = group.compatibility.clone();
                            let group_dur = group.total_duration();

                            div()
                                .w_full()
                                .p_4()
                                .rounded(px(12.0))
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_2()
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
                                                .flex_wrap()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(group.label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(format!(
                                                            "{} clip(s) · {}",
                                                            group.clips.len(),
                                                            format_duration(group_dur)
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded(px(999.0))
                                                        .bg(cbg)
                                                        .text_xs()
                                                        .text_color(cfg)
                                                        .child(clabel),
                                                ),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "card-open-group-{gidx}"
                                            )))
                                            .outline()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("Edit in Timeline")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_clips_in_timeline(
                                                    group_clips_for_btn.clone(),
                                                    group_label_for_btn.clone(),
                                                    group_compat_for_btn.clone(),
                                                    cx,
                                                );
                                            })),
                                        ),
                                )
                                .when(self.concat_enabled && group.requires_review(), |el| {
                                    let is_fm_open = self.force_merge_group_idx == Some(gidx);
                                    let can_split = self.grouping_mode != CardGroupingMode::Format;
                                    let fm_clips = group.clips.clone();
                                    let fm_label = group.label.clone();
                                    let fm_ref_idx = self
                                        .force_merge_ref_idx
                                        .min(fm_clips.len().saturating_sub(1));
                                    let fm_merge_clips: Vec<MergeClip> = fm_clips
                                        .iter()
                                        .map(|c| c.to_merge_clip(c.source_path.clone()))
                                        .collect();
                                    let fm_report = amc_core::analyze_conformance(&fm_merge_clips, fm_ref_idx);
                                    el.child(
                                        div()
                                            .p_2()
                                            .rounded(design::radius::SM)
                                            .bg(design::banner::WARNING.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::banner::WARNING.border)
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0xfcd34d))
                                                            .child("Formats conflict or metadata is incomplete — auto-split compatible groups or Force Merge to conform mismatched clips."),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .when(can_split, |row| {
                                                                row.child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "card-autosplit-{gidx}"
                                                                    )))
                                                                    .primary()
                                                                    .xsmall()
                                                                    .label("Auto-Split Groups")
                                                                    .tooltip("Group clips that share a format, wherever they are on the card")
                                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                                        this.auto_split_by_format(cx);
                                                                    })),
                                                                )
                                                            })
                                                            .child(
                                                                Button::new(SharedString::from(format!(
                                                                    "card-forcemerge-{gidx}"
                                                                )))
                                                                .outline()
                                                                .xsmall()
                                                                .disabled(busy)
                                                                .label(if is_fm_open {
                                                                    "Hide Force Merge"
                                                                } else {
                                                                    "Force Merge…"
                                                                })
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    if this.force_merge_group_idx == Some(gidx) {
                                                                        this.force_merge_group_idx = None;
                                                                    } else {
                                                                        this.force_merge_group_idx = Some(gidx);
                                                                        this.force_merge_ref_idx = 0;
                                                                    }
                                                                    cx.notify();
                                                                })),
                                                            ),
                                                    ),
                                            )
                                            // Inline 2-Step Force Merge Conformance Picker (Swift ConformanceMergeDialog parity)
                                            .when(is_fm_open, |box_el| {
                                                let non_cnt = fm_report.non_conforming_count();
                                                let clips_for_launch = fm_clips.clone();
                                                let label_for_launch = fm_label.clone();
                                                box_el.child(
                                                    div()
                                                        .p_2()
                                                        .rounded(design::radius::SM)
                                                        .bg(design::surface::WELL)
                                                        .border(design::HAIRLINE)
                                                        .border_color(design::ring::DEFAULT)
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1p5()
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
                                                                        .text_color(rgb(0xf8fafc))
                                                                        .child(format!(
                                                                            "Force Merge Reference Format ({non_cnt} of {} clip(s) will conform)",
                                                                            fm_clips.len()
                                                                        )),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_1()
                                                                        .child({
                                                                            let clips_for_queue = fm_clips.clone();
                                                                            let label_for_queue = fm_label.clone();
                                                                            Button::new(SharedString::from(format!(
                                                                                "card-fm-queue-{gidx}"
                                                                            )))
                                                                            .primary()
                                                                            .xsmall()
                                                                            .label("Add Merge to Queue")
                                                                            .tooltip("Queue one merge group that conforms the other clips to the reference clip")
                                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                                let chosen_ref = this.force_merge_ref_idx;
                                                                                this.force_merge_group_idx = None;
                                                                                this.queue_conformance_merge(
                                                                                    clips_for_queue.clone(),
                                                                                    label_for_queue.clone(),
                                                                                    chosen_ref,
                                                                                    cx,
                                                                                );
                                                                            }))
                                                                        })
                                                                        .child(
                                                                    Button::new(SharedString::from(format!(
                                                                        "card-fm-go-{gidx}"
                                                                    )))
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .label("Open in Timeline")
                                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                                        // Preserve natural clip order and forward user-selected conformance reference clip
                                                                        let chosen_ref = this.force_merge_ref_idx;
                                                                        this.force_merge_group_idx = None;
                                                                        this.open_clips_in_timeline_with_conformance(
                                                                            clips_for_launch.clone(),
                                                                            label_for_launch.clone(),
                                                                            MergeCompatibility::Incompatible {
                                                                                reasons: vec![
                                                                                    "Conformance merge requested".into(),
                                                                                ],
                                                                            },
                                                                            Some(chosen_ref),
                                                                            cx,
                                                                        );
                                                                    })),
                                                                        ),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .flex_wrap()
                                                                .gap_1()
                                                                .children(fm_clips.iter().enumerate().map(|(c_idx, entry)| {
                                                                    let is_ref = c_idx == fm_ref_idx;
                                                                    let b = Button::new(SharedString::from(format!(
                                                                        "card-fm-ref-{gidx}-{c_idx}"
                                                                    )))
                                                                    .xsmall()
                                                                    .label(format!(
                                                                        "#{}: {} ({})",
                                                                        c_idx + 1,
                                                                        entry.display_name,
                                                                        entry.format_summary()
                                                                    ));
                                                                    let b = if is_ref { b.primary() } else { b.ghost() };
                                                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                                                        this.force_merge_ref_idx = c_idx;
                                                                        cx.notify();
                                                                    }))
                                                                })),
                                                        )
                                                        .when(non_cnt > 0, |plan_el| {
                                                            let diff_lines: Vec<String> = fm_report
                                                                .clips
                                                                .iter()
                                                                .filter(|c| !c.conforms)
                                                                .take(5)
                                                                .map(|c| {
                                                                    format!(
                                                                        "• #{} {} → re-encode ({})",
                                                                        c.clip_index + 1,
                                                                        c.file_name,
                                                                        c.mismatches.join(", ")
                                                                    )
                                                                })
                                                                .collect();
                                                            plan_el.children(diff_lines.into_iter().map(|line| {
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .child(line)
                                                            }))
                                                        }),
                                                )
                                            }),
                                    )
                                })
                                .children(group.clips.iter().enumerate().map(|(cidx, entry)| {
                                    let eid = entry.id;
                                    let continues = entry.continues_previous;
                                    let mut parts = Vec::new();
                                    if let Some(d) = entry.duration() {
                                        parts.push(format_duration(d));
                                    }
                                    parts.push(entry.format_summary());
                                    if let Some(day) = &entry.recording_day {
                                        if let Some(t) = &entry.recording_time_display {
                                            parts.push(format!("{day} {t}"));
                                        } else {
                                            parts.push(day.clone());
                                        }
                                    } else {
                                        parts.push("Date unknown".to_string());
                                    }
                                    if let Some(shot) = &entry.p2_shot
                                        && shot.is_missing_parts()
                                    {
                                        parts.push("⚠ Missing spanned part".to_string());
                                    }

                                    div()
                                        .id(SharedString::from(format!("card-entry-{eid}")))
                                        .w_full()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(7.0))
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(if continues {
                                            design::ring::ACCENT_SUBTLE
                                        } else {
                                            design::ring::SUBTLE
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_entry(eid, cx);
                                        }))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(if entry.selected {
                                                            rgb(0x60a5fa)
                                                        } else {
                                                            rgb(0x71717a)
                                                        })
                                                        .child(if entry.selected { "☑" } else { "☐" }),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .truncate()
                                                        .child(entry.display_name.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .when(cidx > 0 || gidx > 0, |el| {
                                                    let btn = Button::new(SharedString::from(
                                                        format!("card-span-{eid}"),
                                                    ))
                                                    .xsmall()
                                                    .label(if continues {
                                                        "↳ Continues prev"
                                                    } else {
                                                        "Continues prev"
                                                    });
                                                    let btn = if continues {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    el.child(btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.toggle_continues_previous(eid, cx);
                                                        },
                                                    )))
                                                })
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .truncate()
                                                        .child(parts.join("  ·  ")),
                                                ),
                                        )
                                }))
                        }))
                        // Unselected clips tray (so deselected clips can still be re-checked)
                        .when(selected_count < self.entries.len(), |el| {
                            let unselected: Vec<_> =
                                self.entries.iter().filter(|e| !e.selected).cloned().collect();
                            el.child(
                                div()
                                    .w_full()
                                    .p_4()
                                    .rounded(px(12.0))
                                    .bg(design::surface::SUBSURFACE)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_muted)
                                            .child(format!("EXCLUDED CLIPS ({})", unselected.len())),
                                    )
                                    .children(unselected.into_iter().map(|entry| {
                                        let eid = entry.id;
                                        div()
                                            .id(SharedString::from(format!("card-unselected-{eid}")))
                                            .w_full()
                                            .px_3()
                                            .py_2()
                                            .rounded(px(7.0))
                                            .bg(design::surface::PANEL)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_entry(eid, cx);
                                            }))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(rgb(0x71717a))
                                                    .child("☐"),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(theme_muted)
                                                    .truncate()
                                                    .child(entry.display_name),
                                            )
                                    })),
                            )
                        })
                    }),
            )
    }
}
