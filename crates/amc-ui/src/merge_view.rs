use crate::design;
use crate::icons::{AmcIcon, icon};
use crate::mpv_preview::{
    TimecodeDisplayMode, mpv_bgra_frame_to_render_image, png_bytes_to_render_image,
    render_audio_meter, render_stereo_audio_meter,
};
use crate::queue_card::render_draggable_file_chip;
use crate::waveform_paint::{WaveformPaintCache, WaveformPaintInput, paint_waveform};
use amc_core::{
    AudioMeterTrack, EncodingGroupId, ExportPreset, KeyframeIndex, METER_FLOOR_DB,
    MergeClip, MergeCompatibility, MergeMode, MergePlan, MergeResolution, MergeTransition,
    PresetOptions, QueueItemId, StitchingTimeline, TimelineEditHistory, TimelineMarker, TrimPlan,
    WaveformAmplitudeScale, WaveformEnvelope, analyze_conformance,
    check_stream_copy_compatibility, format_duration, format_timecode,
};
use amc_core::merge::{AudioMeterGroup, LoadedClipTrims, StreamCopyEdit};
use amc_media::{
    CancelFlag, MediaBinaries, MergeError, MergeRunOptions, MpvPlayer,
    extract_audio_meter_track_for_stream, extract_audio_meter_track_with_channels,
    decode_waveform_envelopes, extract_filmstrip_png, probe_file, probe_keyframes,
    run_conformance_merge_with_options, run_merge_reporting,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum MergeEvent {
    RequestSyncFromQueue,
    RequestOpenCameraCard,
    SaveGroupEdits {
        group_id: EncodingGroupId,
        clips: Vec<MergeClip>,
        markers: Vec<TimelineMarker>,
        master_name: String,
        /// The group's clips and trims as the editor last loaded or saved them, so the save
        /// can keep queue changes made since (see `reconcile_timeline_save_with_group`).
        loaded_trims: Vec<(QueueItemId, LoadedClipTrims)>,
    },
    Completed {
        output_path: PathBuf,
        source_paths: Vec<PathBuf>,
        preset_name: String,
        media_duration_secs: Option<f64>,
        encode_duration_secs: f64,
    },
    EnqueueOutput(PathBuf),
    Close,
    /// Reload a group into the editor after its unsaved edits were saved or discarded.
    ReopenGroup(EncodingGroupId),
    /// The Keep / Replace choice for clips that already contain chapters changed.
    ReplaceExistingChaptersChanged(bool),
    /// Show a group clip's metadata (the clip row's info button).
    ShowClipMetadata(QueueItemId),
    /// Play a group clip in the fullscreen player.
    PlayClipFullscreen(QueueItemId),
    /// Move a clip out of the open group; it stays in the queue on its own with the
    /// editor's current trim. The app calls `forget_group_clip` once it has moved.
    MoveClipOutOfGroup {
        group_id: EncodingGroupId,
        clip_id: QueueItemId,
        trim: TrimPlan,
    },
}

/// What the open group's files will be called, for the clip list's "→ name" line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupOutputNames {
    /// The merged file's name when the group merges its clips.
    pub merged: Option<String>,
    /// Whether the merged name comes from the group name (the group has no output name
    /// of its own), so renaming the group in the editor renames the file.
    pub merged_follows_name: bool,
    /// The group name the names were resolved for.
    pub resolved_name: String,
    /// Each clip's own output file name when the group doesn't merge.
    pub per_clip: HashMap<QueueItemId, String>,
}

impl GroupOutputNames {
    /// Resolves the names the way the queue's group and clip cards show them.
    pub fn for_group(
        group: &amc_core::EncodingGroup,
        settings: &amc_core::AppSettings,
        global_preset: ExportPreset,
    ) -> Self {
        let preset = group.effective_preset(global_preset);
        let out_dir = |source: &Path| settings.resolved_output_dir_for(source, preset);
        let file_name = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_string);
        if group.concat_enabled {
            let dir = group
                .items
                .first()
                .map(|i| out_dir(&i.source_path))
                .unwrap_or_else(|| settings.output_dir.clone());
            let path = group.output_path.clone().unwrap_or_else(|| {
                group.resolved_concat_output_path(
                    &dir,
                    global_preset,
                    &settings.preset_options,
                    settings.overwrite_existing,
                )
            });
            let follows = group.output_name.as_deref().is_none_or(|n| n.trim().is_empty());
            return Self {
                merged: file_name(&path),
                merged_follows_name: follows,
                resolved_name: group.name.clone(),
                per_clip: HashMap::new(),
            };
        }
        let processing = settings.effective_filename_processing();
        let per_clip = group
            .items
            .iter()
            .filter_map(|item| {
                let path = item.output_path.clone().unwrap_or_else(|| {
                    item.expected_output_path_with_processing(
                        &out_dir(&item.source_path),
                        preset,
                        &settings.preset_options,
                        settings.effective_filename_template(),
                        &processing,
                        None,
                        settings.overwrite_existing,
                    )
                });
                Some((item.id, file_name(&path)?))
            })
            .collect();
        Self {
            merged: None,
            merged_follows_name: false,
            resolved_name: group.name.clone(),
            per_clip,
        }
    }

    /// The merged file name while the group is called `group_name` in the editor.
    fn merged_name(&self, group_name: &str) -> Option<String> {
        let merged = self.merged.as_ref()?;
        if !self.merged_follows_name || group_name.trim() == self.resolved_name.trim() {
            return Some(merged.clone());
        }
        let stem = amc_core::sanitize_output_stem(group_name.trim())
            .unwrap_or_else(|| "Encoding_Group".to_string());
        Some(match Path::new(merged).extension().and_then(|e| e.to_str()) {
            Some(ext) => format!("{stem}.{ext}"),
            None => stem,
        })
    }
}

/// Where the user was going when the editor held unsaved group edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveIntent {
    /// Back to Queue (button, Escape or the Timeline shortcut).
    Back,
    /// Open a group in the editor, replacing the current edits.
    Reopen(EncodingGroupId),
    /// Replace the timeline with the queue's clips.
    SyncFromQueue,
    /// Replace the timeline with other clips (camera card, capture); see `PendingLoad`.
    Replace,
}

/// A timeline load that waits for the unsaved-edits prompt to be answered.
pub type PendingLoad = Box<dyn FnOnce(&mut MergeView, &mut Window, &mut Context<MergeView>)>;

/// The group state the editor last loaded or saved, to detect unsaved edits.
#[derive(Debug, Clone)]
struct GroupBaseline {
    clips: Vec<MergeClip>,
    markers: Vec<TimelineMarker>,
    name: String,
}

impl GroupBaseline {
    /// Whether the timeline differs in anything Save to Group writes: clip order,
    /// sources, trims, markers or the group name. Probed metadata doesn't count.
    fn differs_from(&self, clips: &[MergeClip], markers: &[TimelineMarker], name: &str) -> bool {
        let same_clips = self.clips.len() == clips.len()
            && self
                .clips
                .iter()
                .zip(clips)
                .all(|(a, b)| a.id == b.id && a.path == b.path && a.trim == b.trim);
        !same_clips || self.markers != markers || self.name != name
    }

    /// Aligns the saved trims to keyframes like the timeline's (Stream Copy) and re-anchors
    /// the saved markers the same way, so an untouched editor stays clean.
    fn align_to_keyframes(&mut self, path: Option<&Path>, keyframes: &HashMap<PathBuf, KeyframeIndex>) {
        let mut changed = false;
        for clip in self.clips.iter_mut() {
            if path.is_some_and(|p| p != clip.path) {
                continue;
            }
            if let Some(index) = keyframes.get(&clip.path) {
                changed |= StitchingTimeline::align_trims_to_keyframes(clip, index);
            }
        }
        if changed {
            let clips = &self.clips;
            self.markers.retain_mut(|m| m.resync_to_clips(clips));
        }
    }

    /// Drops a clip that was moved out of the group and re-anchors the saved markers, as
    /// the app does for the group's own markers.
    fn forget_clip(&mut self, clip_id: QueueItemId) {
        self.clips.retain(|c| c.id != clip_id);
        let clips = &self.clips;
        self.markers.retain_mut(|m| m.resync_to_clips(clips));
    }
}

/// Answers whether the group open in the editor is encoding.
pub type GroupLockProbe = Rc<dyn Fn(&App) -> bool>;

/// A clip-edge trim drag in progress; the whole drag is one undo step.
struct TrimDrag {
    clip_id: QueueItemId,
    start: bool,
    /// The dragged edge's source time when the drag began.
    origin_value: f64,
    origin_x: Pixels,
    /// Timeline scale at the start, kept fixed so the clip doesn't rescale under the mouse.
    secs_per_px: f64,
    before_clips: Vec<MergeClip>,
    before_markers: Vec<TimelineMarker>,
}

#[derive(Clone)]
struct DraggedTimelineClip {
    /// The dragged clips in timeline order: the selection when the clip is part of it.
    ids: Vec<QueueItemId>,
    label: String,
}

struct TimelineClipGhost {
    label: String,
}

impl Render for TimelineClipGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded(design::radius::SM)
            .bg(design::surface::POPOVER)
            .border(design::HAIRLINE)
            .border_color(design::ring::SELECTED)
            .shadow(design::shadow::popover())
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(0xffffff))
            .child(self.label.clone())
    }
}

const MERGE_PRESETS: &[ExportPreset] = &[
    ExportPreset::H264,
    ExportPreset::H265,
    ExportPreset::Av1,
    ExportPreset::Av2,
    ExportPreset::Vp9,
    ExportPreset::ProRes,
    ExportPreset::DnxHr,
    ExportPreset::CineForm,
    ExportPreset::LosslessFfv1,
    ExportPreset::Proxy,
    ExportPreset::TvHevc,
    ExportPreset::TvAvcIntra,
    ExportPreset::XdcamHd422,
    ExportPreset::AudioOnly,
];

const MERGE_FPS_OPTIONS: &[u32] = &[24, 25, 30, 50, 60];

const SEGMENT_COLORS: &[u32] = &[
    0x3b82f6cc, 0x8b5cf6cc, 0x10b981cc, 0xf59e0bcc, 0xec4899cc, 0x06b6d4cc,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackVisualStyle {
    StripAndWave,
    Strip,
    Wave,
    Color,
}

impl TrackVisualStyle {
    fn next(self) -> Self {
        match self {
            Self::StripAndWave => Self::Strip,
            Self::Strip => Self::Wave,
            Self::Wave => Self::Color,
            Self::Color => Self::StripAndWave,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::StripAndWave => "Strip+Wave",
            Self::Strip => "Strip",
            Self::Wave => "Wave",
            Self::Color => "Color",
        }
    }
}

/// Seconds between ruler labels for `total` seconds across `width` px: labels sit about
/// 115 px apart on a 1/2/5 × 10ⁿ grid (Swift's ruler step).
fn ruler_interval(total: f64, width: f64) -> f64 {
    let scale = (width / total.max(0.01)).max(0.01);
    let label_spacing = 115.0;
    let per_label = (label_spacing / scale).max(1e-3);
    let step = 10f64.powf(per_label.max(1.0).log10().floor());
    let ratio = per_label / step;
    step * if ratio > 5.0 {
        10.0
    } else if ratio > 2.0 {
        5.0
    } else {
        2.0
    }
}

/// Applies a signed shuttle speed to the player: negative plays backwards.
fn apply_shuttle_rate(player: &mut MpvPlayer, speed: f64) {
    let _ = player.set_reverse(speed < 0.0);
    let _ = player.set_speed(speed.abs().max(0.1));
}

/// "1×", "1.5×", "-3×".
fn shuttle_rate_label(speed: f64) -> String {
    if speed.fract().abs() < 1e-9 {
        format!("{speed:.0}×")
    } else {
        format!("{speed:.1}×")
    }
}

fn normalized_range(range_in: Option<f64>, range_out: Option<f64>, total: f64) -> Option<(f64, f64)> {
    let total = total.max(0.0);
    if total <= 0.05 {
        return None;
    }
    let (a, b) = match (range_in, range_out) {
        (Some(i), Some(o)) => (i, o),
        _ => return None,
    };
    let start = a.min(b).clamp(0.0, total);
    let end = a.max(b).clamp(0.0, total);
    if end - start >= 0.05 {
        Some((start, end))
    } else {
        None
    }
}

pub struct MergeView {
    focus_handle: FocusHandle,
    binaries: MediaBinaries,
    output_dir: PathBuf,
    preset_options: PresetOptions,

    clips: Vec<MergeClip>,
    editing_group_id: Option<EncodingGroupId>,
    selected_clip_id: Option<QueueItemId>,
    selected_clip_ids: HashSet<QueueItemId>,
    history: TimelineEditHistory,
    markers: Vec<TimelineMarker>,
    editing_marker_idx: Option<usize>,
    marker_label_input: Entity<InputState>,
    range_in: Option<f64>,
    range_out: Option<f64>,
    range_tool_active: bool,
    range_drag_anchor: Option<f64>,
    scrub_dragging: bool,
    waveform_gain_scale: f32,
    show_cut_info: bool,
    show_audio_meter: bool,
    clip_audio_meters: HashMap<PathBuf, AudioMeterTrack>,
    peak_hold_l_db: f32,
    peak_hold_r_db: f32,
    track_visuals: TrackVisualStyle,
    clip_filmstrips: HashMap<PathBuf, Arc<RenderImage>>,
    /// One envelope per source, all channels merged (Swift `PreviewAssets.waveformEnvelope`).
    clip_waveforms: HashMap<PathBuf, Arc<Vec<WaveformEnvelope>>>,
    /// Built waveform paths per clip block.
    clip_wave_paint: HashMap<QueueItemId, Rc<RefCell<Option<WaveformPaintCache>>>>,
    visuals_requested: HashSet<PathBuf>,
    clip_keyframes: HashMap<PathBuf, KeyframeIndex>,
    keyframes_requested: HashSet<PathBuf>,
    native_mxf_trimmed_merge: bool,
    export_stitch_markers: bool,
    /// Replace chapters that clips already contain with clip-boundary chapters.
    replace_existing_chapters: bool,
    ignore_stitch_timecode_trim_offset: bool,

    // Live mpv sequence preview state
    player: Option<Arc<Mutex<MpvPlayer>>>,
    player_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    loaded_clip_index: Option<usize>,
    loaded_clip_path: Option<PathBuf>,
    playhead: f64,
    is_playing: bool,
    loop_enabled: bool,
    timecode_mode: TimecodeDisplayMode,
    shuttle_speed: f64,
    pending_seek_source_time: Option<f64>,
    timeline_zoom: f32,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    _poll_task: Option<Task<()>>,

    // Export settings
    mode: MergeMode,
    resolution: MergeResolution,
    transition: MergeTransition,
    fps: u32,
    preset: ExportPreset,
    output_stem_input: Entity<InputState>,

    // Execution state
    is_merging: bool,
    progress: f64,
    speed_label: Option<String>,
    eta_label: Option<String>,
    cancel_flag: Option<CancelFlag>,
    last_output: Option<PathBuf>,
    notice: Option<String>,
    /// Two-step Conformance ("Force") Merge modal dialog (`Some(1)` = Pick Reference, `Some(2)` = Review & Confirm).
    conformance_dialog_step: Option<u8>,
    conformance_dialog_ref_idx: usize,
    /// Reports whether the group being edited is encoding (set by the queue when it opens a group).
    group_lock_probe: Option<GroupLockProbe>,
    /// Last probe result, refreshed on render. Timeline edits and Save are blocked while true.
    group_locked: bool,
    /// False while editing a group whose clips are each saved as their own file: readouts
    /// describe the selected clip, markers can't be added and the merge export panel hides.
    merges_clips: bool,
    /// Group state at load or last save; edits since then are unsaved.
    group_baseline: Option<GroupBaseline>,
    /// The queue's trims for the group's clips at load or last save. Stream Copy aligns
    /// the baseline's trims to keyframes, so it can't tell a queue trim edit on its own.
    group_queue_trims: HashMap<QueueItemId, TrimPlan>,
    /// Save / Discard / Cancel prompt shown when leaving with unsaved group edits.
    leave_prompt: Option<LeaveIntent>,
    /// The load behind `LeaveIntent::Replace`, run once the prompt is answered.
    pending_load: Option<PendingLoad>,
    /// Set when the prompt saves and then continues, so the app stays on the editor.
    save_continues: bool,
    trim_drag: Option<TrimDrag>,
    /// Where dragged clips would land: the gap index and its x position in the window.
    clip_drop_target: Option<(usize, Pixels, usize)>,
    /// The clip path whose keyframes Stream Copy is scanning; one scan runs at a time.
    keyframe_scan_in_flight: Option<PathBuf>,
    /// Whether stored trims were aligned to keyframes since Stream Copy was chosen.
    stream_copy_trims_aligned: bool,
    /// Output names for the open group's clip rows.
    group_output_names: GroupOutputNames,
    /// Channel count of each audio stream per clip, probed for the source meter.
    clip_audio_layouts: HashMap<PathBuf, Vec<Option<u32>>>,
    /// Audio stream (0-based) chosen for preview playback and metering; `None` = the first.
    meter_stream: Option<usize>,
    /// Per-stream source meters for clips whose audio isn't a single stereo stream.
    clip_stream_meters: HashMap<(PathBuf, usize), AudioMeterTrack>,
    stream_meters_requested: HashSet<(PathBuf, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for MergeView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(player) = &self.player
            && let Ok(p) = player.lock()
        {
            let _ = p.set_paused(true);
        }
    }
}

impl EventEmitter<MergeEvent> for MergeView {}

impl MergeView {
    pub fn new(
        binaries: MediaBinaries,
        output_dir: PathBuf,
        preset_options: PresetOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let output_stem_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("merged_timeline");
            st.set_value("merged_timeline", window, cx);
            st
        });
        let marker_label_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Marker note / label…")
        });
        let marker_sub = cx.subscribe_in(&marker_label_input, window, |this, state, ev, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::PressEnter { .. })
                && let Some(midx) = this.editing_marker_idx.take()
            {
                let text = state.read(cx).value().trim().to_string();
                if let Some(m) = this.markers.get_mut(midx)
                    && !text.is_empty()
                {
                    m.label = text;
                }
                cx.notify();
            }
        });
        let stem_sub = cx.subscribe_in(&output_stem_input, window, |_, _, ev, _, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                cx.notify();
            }
        });

        // Initialize `libmpv` lazily on first clip load/seek so cold app startup never pays for
        // a second player instance or background polling when MergeView is unused.
        Self {
            focus_handle: cx.focus_handle(),
            binaries,
            output_dir,
            preset_options,
            clips: Vec::new(),
            editing_group_id: None,
            selected_clip_id: None,
            selected_clip_ids: HashSet::new(),
            history: TimelineEditHistory::new(40),
            markers: Vec::new(),
            editing_marker_idx: None,
            marker_label_input,
            range_in: None,
            range_out: None,
            range_tool_active: false,
            range_drag_anchor: None,
            scrub_dragging: false,
            waveform_gain_scale: 1.0,
            show_cut_info: false,
            show_audio_meter: true,
            clip_audio_meters: HashMap::new(),
            peak_hold_l_db: METER_FLOOR_DB,
            peak_hold_r_db: METER_FLOOR_DB,
            track_visuals: TrackVisualStyle::StripAndWave,
            clip_filmstrips: HashMap::new(),
            clip_waveforms: HashMap::new(),
            clip_wave_paint: HashMap::new(),
            visuals_requested: HashSet::new(),
            clip_keyframes: HashMap::new(),
            keyframes_requested: HashSet::new(),
            native_mxf_trimmed_merge: true,
            export_stitch_markers: false,
            replace_existing_chapters: false,
            ignore_stitch_timecode_trim_offset: false,
            player: None,
            player_error: None,
            current_frame: None,
            loaded_clip_index: None,
            loaded_clip_path: None,
            playhead: 0.0,
            is_playing: false,
            loop_enabled: false,
            timecode_mode: TimecodeDisplayMode::Smpte,
            shuttle_speed: 1.0,
            pending_seek_source_time: None,
            timeline_zoom: 1.0,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            _poll_task: None,
            mode: MergeMode::Reencode,
            resolution: MergeResolution::MatchFirst,
            transition: MergeTransition::Cut,
            fps: 25,
            preset: ExportPreset::H264,
            output_stem_input,
            is_merging: false,
            progress: 0.0,
            speed_label: None,
            eta_label: None,
            cancel_flag: None,
            last_output: None,
            notice: None,
            conformance_dialog_step: None,
            conformance_dialog_ref_idx: 0,
            group_lock_probe: None,
            group_locked: false,
            merges_clips: true,
            group_baseline: None,
            group_queue_trims: HashMap::new(),
            leave_prompt: None,
            pending_load: None,
            save_continues: false,
            trim_drag: None,
            clip_drop_target: None,
            keyframe_scan_in_flight: None,
            stream_copy_trims_aligned: false,
            group_output_names: GroupOutputNames::default(),
            clip_audio_layouts: HashMap::new(),
            meter_stream: None,
            clip_stream_meters: HashMap::new(),
            stream_meters_requested: HashSet::new(),
            _subscriptions: vec![stem_sub, marker_sub],
        }
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        output_dir: PathBuf,
        preset_options: PresetOptions,
        cx: &mut Context<Self>,
    ) {
        self.binaries = binaries;
        self.output_dir = output_dir;
        self.preset_options = preset_options;
        cx.notify();
    }

    /// Applies the saved Keep / Replace choice for clips that already contain chapters.
    pub fn set_replace_existing_chapters(&mut self, replace: bool, cx: &mut Context<Self>) {
        self.replace_existing_chapters = replace;
        cx.notify();
    }

    /// Applies SwiftUI `EncodingSettingsView` / `MetadataSettingsView` merge policy flags.
    pub fn set_merge_policy(
        &mut self,
        native_mxf_trimmed_merge: bool,
        export_stitch_markers: bool,
        ignore_stitch_timecode_trim_offset: bool,
        cx: &mut Context<Self>,
    ) {
        self.native_mxf_trimmed_merge = native_mxf_trimmed_merge;
        self.export_stitch_markers = export_stitch_markers;
        self.ignore_stitch_timecode_trim_offset = ignore_stitch_timecode_trim_offset;
        cx.notify();
    }

    /// Snaps the current sequence playhead to the nearest keyframe of the clip beneath it
    /// (probing keyframes via `ffprobe` in the background on first request).
    fn snap_playhead_to_keyframe(&mut self, cx: &mut Context<Self>) {
        let Some(loc) = StitchingTimeline::location_at(&self.clips, self.playhead) else {
            return;
        };
        let Some(clip) = self.clips.get(loc.clip_index) else {
            return;
        };
        let clip_path = clip.path.clone();
        if let Some(index) = self.clip_keyframes.get(&clip_path) {
            if let Some(snapped_src) = index.nearest(loc.source_time) {
                let trim_in = clip.trim.start.unwrap_or(0.0);
                let clip_dur = clip.effective_duration();
                let clamped_offset = (snapped_src - trim_in).clamp(0.0, clip_dur);
                let clip_seq_start: f64 = self.clips[..loc.clip_index]
                    .iter()
                    .map(|c| c.effective_duration())
                    .sum();
                let target_seq = clip_seq_start + clamped_offset;
                self.seek_sequence(target_seq, false, cx);
                self.notice = Some(format!(
                    "Snapped to keyframe @ {} (source {})",
                    format_duration(target_seq),
                    format_duration(snapped_src)
                ));
                cx.notify();
            } else {
                self.notice = Some("No keyframes found for this clip.".into());
                cx.notify();
            }
            return;
        }
        if self.keyframes_requested.contains(&clip_path) {
            return;
        }
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            self.notice = Some("ffprobe not found — cannot scan keyframes.".into());
            cx.notify();
            return;
        };
        self.keyframes_requested.insert(clip_path.clone());
        self.notice = Some(format!("Scanning keyframes for {}…", clip.file_name()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let p = clip_path.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    probe_keyframes(&ffprobe, &p)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(index) => {
                        let count = index.timestamps.len();
                        view.clip_keyframes.insert(clip_path.clone(), index);
                        view.notice = Some(format!("Loaded {count} keyframes — snapping playhead…"));
                        view.snap_playhead_to_keyframe(cx);
                    }
                    Err(err) => {
                        view.keyframes_requested.remove(&clip_path);
                        view.notice = Some(format!("Keyframe scan failed: {err}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn is_stream_copy(&self) -> bool {
        self.mode == MergeMode::StreamCopy
    }

    /// Stream Copy cuts land on keyframes, so scan every clip in the background (one at a
    /// time, like Swift's keyframe task) and align stored trims as indices arrive.
    fn ensure_stream_copy_keyframes(&mut self, cx: &mut Context<Self>) {
        if !self.is_stream_copy() {
            self.stream_copy_trims_aligned = false;
            return;
        }
        if !self.stream_copy_trims_aligned && self.trim_drag.is_none() {
            self.stream_copy_trims_aligned = true;
            self.align_stream_copy_trims(None);
        }
        if self.keyframe_scan_in_flight.is_some() {
            return;
        }
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            return;
        };
        let Some(path) = self
            .clips
            .iter()
            .map(|c| &c.path)
            .find(|p| !self.clip_keyframes.contains_key(*p) && !self.keyframes_requested.contains(*p))
            .cloned()
        else {
            return;
        };
        self.keyframes_requested.insert(path.clone());
        self.keyframe_scan_in_flight = Some(path.clone());
        cx.spawn(async move |this, cx| {
            let probe_path = path.clone();
            let res = cx
                .background_executor()
                .spawn(async move { probe_keyframes(&ffprobe, &probe_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.keyframe_scan_in_flight.as_ref() == Some(&path) {
                    view.keyframe_scan_in_flight = None;
                }
                // An unreadable file gets an empty index: its edits fall back to frames.
                view.clip_keyframes.insert(path.clone(), res.unwrap_or_default());
                view.align_stream_copy_trims(Some(&path));
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves stored trims onto keyframes for clips at `path` (or all clips). The group
    /// baseline is aligned the same way, so alignment doesn't count as an unsaved edit.
    fn align_stream_copy_trims(&mut self, path: Option<&Path>) -> bool {
        if !self.is_stream_copy() {
            return false;
        }
        let dragging = self.trim_drag.as_ref().map(|d| d.clip_id);
        let mut changed = false;
        for clip in self.clips.iter_mut() {
            if path.is_some_and(|p| p != clip.path) || Some(clip.id) == dragging {
                continue;
            }
            if let Some(index) = self.clip_keyframes.get(&clip.path) {
                changed |= StitchingTimeline::align_trims_to_keyframes(clip, index);
            }
        }
        if let Some(base) = self.group_baseline.as_mut() {
            base.align_to_keyframes(path, &self.clip_keyframes);
        }
        if changed {
            self.resync_markers_to_clips();
            self.playhead = self.playhead.min(StitchingTimeline::total_duration(&self.clips));
        }
        changed
    }

    /// Snaps a range boundary to a frame, or to a keyframe in Stream Copy.
    fn snap_range_time(&self, sequence_time: f64) -> f64 {
        StitchingTimeline::snap_sequence_range_boundary(
            &self.clips,
            sequence_time,
            |p| self.clip_keyframes.get(p),
            self.is_stream_copy(),
        )
    }

    pub fn pause_playback(&mut self, cx: &mut Context<Self>) {
        self.is_playing = false;
        self.shuttle_speed = 1.0;
        if let Some(player) = &self.player
            && let Ok(mut p) = player.lock()
        {
            let _ = p.set_paused(true);
            apply_shuttle_rate(&mut p, 1.0);
        }
        cx.notify();
    }

    /// Replaces the timeline with `clips` (Sync from Queue). With unsaved group edits it
    /// asks first, and the confirmed choice syncs from the queue again.
    pub fn set_clips(&mut self, clips: Vec<MergeClip>, cx: &mut Context<Self>) {
        if !self.request_leave(LeaveIntent::SyncFromQueue, cx) {
            return;
        }
        self.replace_clips(clips, cx);
    }

    fn replace_clips(&mut self, clips: Vec<MergeClip>, cx: &mut Context<Self>) {
        self.pause_playback(cx);
        self.editing_group_id = None;
        self.group_lock_probe = None;
        self.group_locked = false;
        self.merges_clips = true;
        self.group_baseline = None;
        self.group_queue_trims.clear();
        self.leave_prompt = None;
        self.pending_load = None;
        self.trim_drag = None;
        self.stream_copy_trims_aligned = false;
        self.group_output_names = GroupOutputNames::default();
        self.history.clear();
        self.markers.clear();
        self.range_in = None;
        self.range_out = None;
        self.clips = clips;
        // Prune visual/meter caches to active clip paths so decoded RenderImage bitmaps don't leak.
        let active_paths: HashSet<PathBuf> = self.clips.iter().map(|c| c.path.clone()).collect();
        self.clip_filmstrips.retain(|p, _| active_paths.contains(p));
        self.clip_waveforms.retain(|p, _| active_paths.contains(p));
        let active_ids: HashSet<QueueItemId> = self.clips.iter().map(|c| c.id).collect();
        self.clip_wave_paint.retain(|id, _| active_ids.contains(id));
        self.clip_audio_meters.retain(|p, _| active_paths.contains(p));
        self.clip_keyframes.retain(|p, _| active_paths.contains(p));
        // Forget requests with the indices, or a clip seen before is never scanned again.
        self.keyframes_requested.retain(|p| active_paths.contains(p));
        self.visuals_requested.retain(|p| active_paths.contains(p));
        self.clip_audio_layouts.retain(|p, _| active_paths.contains(p));
        self.clip_stream_meters.retain(|(p, _), _| active_paths.contains(p));
        self.stream_meters_requested.retain(|(p, _)| active_paths.contains(p));
        self.selected_clip_id = self.clips.first().map(|c| c.id);
        self.playhead = 0.0;
        self.loaded_clip_index = None;
        self.loaded_clip_path = None;
        self.current_frame = None;
        self.notice = None;
        if let Some(first_fps) = self.clips.iter().find_map(|c| c.fps) {
            self.fps = nearest_merge_fps(first_fps);
        }
        // Auto-select Stream Copy if all clips are compatible, else Reencode
        let compat = check_stream_copy_compatibility(&self.clips);
        if compat.is_compatible() && self.clips.len() >= 2 {
            self.mode = MergeMode::StreamCopy;
        } else {
            self.mode = MergeMode::Reencode;
        }
        self.schedule_clip_visuals(cx);
        self.probe_clips_without_duration(cx);
        if !self.clips.is_empty() {
            self.seek_sequence(0.0, false, cx);
        }
        cx.notify();
    }

    /// Probes clips loaded before their metadata was known (a capture or queue item still
    /// being probed, or a load that waited behind the unsaved-edits prompt), so they don't
    /// show as one-second clips.
    fn probe_clips_without_duration(&mut self, cx: &mut Context<Self>) {
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            return;
        };
        let mut seen = HashSet::new();
        let paths: Vec<PathBuf> = self
            .clips
            .iter()
            .filter(|c| c.source_duration.is_none_or(|d| !d.is_finite() || d <= 0.0))
            .filter(|c| seen.insert(c.path.clone()))
            .map(|c| c.path.clone())
            .collect();
        for path in paths {
            let ffprobe = ffprobe.clone();
            cx.spawn(async move |this, cx| {
                let probe_path = path.clone();
                let meta = cx
                    .background_executor()
                    .spawn(async move { probe_file(&ffprobe, &probe_path).ok() })
                    .await;
                let Some(meta) = meta else {
                    return;
                };
                let probed = MergeClip::from_metadata(Uuid::new_v4(), path.clone(), TrimPlan::default(), Some(&meta));
                let _ = this.update(cx, |view, cx| {
                    view.update_clip_metadata_by_path(&path, &probed, cx);
                });
            })
            .detach();
        }
    }

    fn schedule_clip_visuals(&mut self, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            return;
        };
        let to_load: Vec<(PathBuf, Option<f64>, bool, u32)> = self
            .clips
            .iter()
            .filter_map(|c| {
                if self.visuals_requested.insert(c.path.clone()) {
                    Some((
                        c.path.clone(),
                        c.source_duration.filter(|&d| d > 0.0),
                        c.has_audio,
                        c.audio_channels.unwrap_or(2),
                    ))
                } else {
                    None
                }
            })
            .collect();
        for (path, duration, has_audio, channels) in to_load {
            let ff_strip = ffmpeg.clone();
            let path_strip_bg = path.clone();
            let path_strip_key = path.clone();
            cx.spawn(async move |this, cx| {
                let strip = cx
                    .background_executor()
                    .spawn(async move {
                        extract_filmstrip_png(&ff_strip, &path_strip_bg, duration, 6, 80, 45)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;
                if let Some(img) = strip {
                    let _ = this.update(cx, |view, cx| {
                        view.clip_filmstrips.insert(path_strip_key, img);
                        cx.notify();
                    });
                }
            })
            .detach();

            if has_audio {
                let ff_wave = ffmpeg.clone();
                let path_wave_bg = path.clone();
                let path_wave_key = path.clone();
                cx.spawn(async move |this, cx| {
                    let wave = cx
                        .background_executor()
                        .spawn(async move {
                            let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
                            decode_waveform_envelopes(
                                &ff_wave,
                                &path_wave_bg,
                                None,
                                channels,
                                duration.unwrap_or(0.0),
                                &cancel,
                                |_| {},
                            )
                            .ok()
                            .and_then(|channels| WaveformEnvelope::merging(&channels))
                        })
                        .await;
                    if let Some(envelope) = wave {
                        let _ = this.update(cx, |view, cx| {
                            view.clip_waveforms.insert(path_wave_key, Arc::new(vec![envelope]));
                            cx.notify();
                        });
                    }
                })
                .detach();

                // Probe the audio stream layout so the meter can show multi-mono and
                // multichannel tracks (Swift SourceAudioMeterPanel).
                if let Some(ffprobe) = self.binaries.ffprobe.clone() {
                    let path_probe_bg = path.clone();
                    let path_probe_key = path.clone();
                    cx.spawn(async move |this, cx| {
                        let layout = cx
                            .background_executor()
                            .spawn(async move {
                                probe_file(&ffprobe, &path_probe_bg).ok().map(|m| {
                                    m.audio_streams.iter().map(|a| a.channels).collect::<Vec<_>>()
                                })
                            })
                            .await;
                        if let Some(layout) = layout {
                            let _ = this.update(cx, |view, cx| {
                                view.clip_audio_layouts.insert(path_probe_key, layout);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }

                // Extract per-clip source stereo dBFS audio meter track for live playback VU meter
                let ff_meter = ffmpeg.clone();
                let path_meter_bg = path.clone();
                let path_meter_key = path;
                cx.spawn(async move |this, cx| {
                    let track = cx
                        .background_executor()
                        .spawn(async move {
                            extract_audio_meter_track_with_channels(
                                &ff_meter,
                                &path_meter_bg,
                                Some(2),
                                30,
                            )
                            .ok()
                        })
                        .await;
                    if let Some(meter) = track {
                        let _ = this.update(cx, |view, cx| {
                            view.clip_audio_meters.insert(path_meter_key, meter);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
    }

    /// What the source meter shows for `path`: `None` for a single stereo (or unknown)
    /// stream, which the stereo meter covers; otherwise the streams' meter groups and the
    /// selected stream.
    fn meter_layout_for(&self, path: &Path) -> Option<(Vec<AudioMeterGroup>, usize)> {
        let layout = self.clip_audio_layouts.get(path)?;
        if layout.len() <= 1 && layout.first().copied().flatten().unwrap_or(2) <= 2 {
            return None;
        }
        let stream = self.meter_stream.filter(|&s| s < layout.len()).unwrap_or(0);
        Some((AudioMeterGroup::groups(layout), stream))
    }

    /// The streams (index, channels) the meter needs for `path` right now.
    fn metered_streams_for(&self, path: &Path) -> Vec<(usize, u32)> {
        let Some((groups, stream)) = self.meter_layout_for(path) else {
            return Vec::new();
        };
        let layout = &self.clip_audio_layouts[path];
        let channels = |t: usize| layout.get(t).copied().flatten().unwrap_or(2).clamp(1, 8);
        match groups.iter().find(|g| g.tracks.contains(&stream)) {
            Some(g) if g.is_multi_mono() => g.tracks.iter().map(|&t| (t, 1)).collect(),
            _ => vec![(stream, channels(stream))],
        }
    }

    /// mpv's 1-based audio track for `path` given the chosen stream, or `None` (automatic)
    /// when the clip doesn't have it.
    fn preview_audio_track_for(&self, path: &Path) -> Option<usize> {
        let stream = self.meter_stream?;
        let count = self.clip_audio_layouts.get(path)?.len();
        (stream < count).then_some(stream + 1)
    }

    /// Extracts the meters the clip under the playhead needs, one stream after another so a
    /// card with eight mono tracks doesn't start eight decoders at once.
    fn ensure_stream_meters(&mut self, cx: &mut Context<Self>) {
        if !self.show_audio_meter {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            return;
        };
        let Some(loc) = StitchingTimeline::location_at(&self.clips, self.playhead) else {
            return;
        };
        let Some(path) = self.clips.get(loc.clip_index).map(|c| c.path.clone()) else {
            return;
        };
        let needed: Vec<(usize, u32)> = self
            .metered_streams_for(&path)
            .into_iter()
            .filter(|&(t, _)| self.stream_meters_requested.insert((path.clone(), t)))
            .collect();
        if needed.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for (stream, channels) in needed {
                let ff = ffmpeg.clone();
                let p = path.clone();
                let meter = cx
                    .background_executor()
                    .spawn(async move {
                        extract_audio_meter_track_for_stream(&ff, &p, Some(stream), Some(channels), 30).ok()
                    })
                    .await;
                let Some(meter) = meter else {
                    continue;
                };
                let key = (path.clone(), stream);
                if this
                    .update(cx, |view, cx| {
                        view.clip_stream_meters.insert(key, meter);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Chooses the audio stream to preview and meter (a meter group or a mono bar).
    fn select_meter_stream(&mut self, stream: usize, cx: &mut Context<Self>) {
        self.meter_stream = Some(stream);
        let track = self
            .loaded_clip_path
            .as_deref()
            .and_then(|p| self.preview_audio_track_for(p));
        if let Some(player) = &self.player
            && let Ok(p) = player.lock()
        {
            let _ = p.set_audio_track(track);
        }
        cx.notify();
    }

    /// The source meter for clips with several audio streams or more than two channels:
    /// mono tracks side by side (click one to hear it) or every channel of the chosen
    /// stream, with a picker for the other streams. `None` leaves it to the stereo meter.
    fn render_stream_meter(
        &self,
        path: &Path,
        source_time: f64,
        mono_font: SharedString,
        border: Hsla,
        muted: Hsla,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let (groups, stream) = self.meter_layout_for(path)?;
        let groups = groups.as_slice();
        let layout = self.clip_audio_layouts.get(path).cloned().unwrap_or_default();
        let sample_for = |t: usize| {
            self.clip_stream_meters
                .get(&(path.to_path_buf(), t))
                .and_then(|m| m.sample_at(source_time))
        };
        let selected_group = groups.iter().find(|g| g.tracks.contains(&stream));
        let multi_mono = selected_group.filter(|g| g.is_multi_mono());
        let meter: AnyElement = match multi_mono {
            Some(group) => div()
                .w_full()
                .px_2()
                .py_1()
                .rounded(design::radius::SM)
                .bg(design::surface::WELL)
                .border(design::HAIRLINE)
                .border_color(design::ring::SUBTLE)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(group.tracks.iter().map(|&t| {
                    let sample = sample_for(t).unwrap_or_default();
                    let peak = sample.peak_db(0);
                    let frac = amc_core::db_to_meter_fraction(peak);
                    let fill = if peak >= -1.0 {
                        rgb(0xef4444)
                    } else if peak >= -9.0 {
                        rgb(0xf59e0b)
                    } else {
                        rgb(0x22c55e)
                    };
                    let active = t == stream;
                    div()
                        .id(SharedString::from(format!("mono-meter-{t}")))
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .tooltip(design::tooltip(format!("Listen to track {}", t + 1)))
                        .on_click(cx.listener(move |this, _, _, cx| this.select_meter_stream(t, cx)))
                        .child(
                            div()
                                .w(px(18.0))
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(if active { Hsla::from(rgb(0x93c5fd)) } else { muted })
                                .child(format!("{}", t + 1)),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .h(px(5.0))
                                .rounded(px(3.0))
                                .overflow_hidden()
                                .bg(design::surface::CANVAS)
                                .border(design::HAIRLINE)
                                .border_color(if active { design::ring::SELECTED } else { design::ring::SUBTLE })
                                .when(frac > 0.005, |el| {
                                    el.child(div().absolute().left_0().top_0().bottom_0().w(relative(frac)).bg(fill))
                                }),
                        )
                        .child(
                            div()
                                .w(px(40.0))
                                .text_right()
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(muted)
                                .child(if peak <= METER_FLOOR_DB + 0.5 {
                                    "-∞".to_string()
                                } else {
                                    format!("{peak:+.1}")
                                }),
                        )
                }))
                .into_any_element(),
            None => {
                let channels = layout.get(stream).copied().flatten().unwrap_or(2).clamp(1, 8) as usize;
                let sample = sample_for(stream).unwrap_or_default();
                let holds = sample.channel_peak_db;
                render_audio_meter(sample, channels, &holds, mono_font.clone(), border, muted)
            }
        };
        let total_channels = layout.get(stream).copied().flatten().unwrap_or(0);
        let caption = if multi_mono.is_some() {
            Some(format!("Preview: track {} · click a mono meter to listen to it", stream + 1))
        } else if total_channels > 8 {
            Some(format!("Channels 1–8 of {total_channels}"))
        } else {
            None
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(meter)
            .when_some(caption, |el, text| {
                el.child(div().text_xs().text_color(muted).child(text))
            })
            .when(groups.len() > 1, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child("Track:"))
                        .children(groups.iter().map(|g| {
                            let id = g.id();
                            let active = g.tracks.contains(&stream);
                            let label = if g.is_multi_mono() {
                                format!("Mono tracks ({})", g.tracks.len())
                            } else {
                                match layout.get(id).copied().flatten() {
                                    Some(ch) => format!("Track {} · {ch} ch", id + 1),
                                    None => format!("Track {}", id + 1),
                                }
                            };
                            let btn = Button::new(SharedString::from(format!("meter-group-{id}")))
                                .xsmall()
                                .label(label)
                                .tooltip("Audio track for preview playback and metering");
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                if !active {
                                    this.select_meter_stream(id, cx);
                                }
                            }))
                        })),
                )
            })
            .into_any_element()
            .into()
    }

    fn cycle_waveform_gain_scale(&mut self, cx: &mut Context<Self>) {
        self.waveform_gain_scale = match self.waveform_gain_scale as u32 {
            1 => 2.0,
            2 => 4.0,
            4 => 8.0,
            8 => 16.0,
            _ => 1.0,
        };
        // Envelopes keep full precision, so a new gain only repaints.
        cx.notify();
    }

    /// Updates probed metadata in place for any clip matching `path` without resetting timeline edits,
    /// markers, undo history, or other clips.
    pub fn update_clip_metadata_by_path(
        &mut self,
        path: &std::path::Path,
        probed: &MergeClip,
        cx: &mut Context<Self>,
    ) {
        let copy_metadata = |clip: &mut MergeClip| {
            clip.source_duration = probed.source_duration;
            clip.has_video = probed.has_video;
            clip.has_audio = probed.has_audio;
            clip.video_codec = probed.video_codec.clone();
            clip.dimensions = probed.dimensions;
            clip.fps = probed.fps;
            clip.pixel_format = probed.pixel_format.clone();
            clip.audio_codec = probed.audio_codec.clone();
            clip.audio_sample_rate = probed.audio_sample_rate;
            clip.audio_channels = probed.audio_channels;
            clip.start_timecode = probed.start_timecode.clone();
            clip.pixel_aspect_ratio = probed.pixel_aspect_ratio.clone();
        };
        let mut updated = false;
        for clip in self.clips.iter_mut().filter(|c| c.path == path) {
            copy_metadata(clip);
            updated = true;
        }
        // The saved copy needs the duration too, or Stream Copy keyframe alignment would
        // move only the timeline's trims and count as an edit.
        if let Some(base) = self.group_baseline.as_mut() {
            base.clips.iter_mut().filter(|c| c.path == path).for_each(copy_metadata);
        }
        if updated {
            if let Some(first_fps) = self.clips.iter().find_map(|c| c.fps) {
                self.fps = nearest_merge_fps(first_fps);
            }
            // Trims align to keyframes only once the clip's duration is known.
            self.stream_copy_trims_aligned = false;
            cx.notify();
        }
    }

    /// Loads clips from the Memory Card Import view with a prefilled master name, preset, and mode.
    /// With unsaved group edits the load waits for the Save / Discard / Cancel prompt.
    pub fn load_from_camera_card(
        &mut self,
        clips: Vec<MergeClip>,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_unsaved_group_edits(cx) {
            self.run_after_leave_confirm(
                Box::new(move |mv, window, cx| {
                    mv.load_clips(clips, master_name, preset, preferred_mode, window, cx);
                }),
                window,
                cx,
            );
            return;
        }
        self.load_clips(clips, master_name, preset, preferred_mode, window, cx);
    }

    fn load_clips(
        &mut self,
        clips: Vec<MergeClip>,
        master_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = master_name.trim().to_string();
        if !stem.is_empty() {
            self.output_stem_input.update(cx, |input, cx| {
                input.set_value(stem, window, cx);
            });
        }
        if MERGE_PRESETS.contains(&preset) {
            self.preset = preset;
        }
        self.replace_clips(clips, cx);
        self.mode = preferred_mode;
        cx.notify();
    }

    /// Opens the Conformance ("Force") Merge dialog pre-targeted to `ref_idx` (e.g., from Camera Card Import).
    pub fn open_conformance_merge_dialog(&mut self, ref_idx: usize, cx: &mut Context<Self>) {
        if self.clips.len() >= 2 {
            self.conformance_dialog_ref_idx = ref_idx.min(self.clips.len() - 1);
            self.conformance_dialog_step = Some(1);
            cx.notify();
        }
    }

    /// Opens an `EncodingGroup` from the queue inside the Timeline Editor so trims,
    /// splits, and clip reordering can be saved back to the group.
    #[allow(clippy::too_many_arguments)]
    pub fn load_from_group(
        &mut self,
        group_id: EncodingGroupId,
        clips: Vec<MergeClip>,
        markers: Vec<TimelineMarker>,
        group_name: String,
        preset: ExportPreset,
        preferred_mode: MergeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let queue_trims = clips.iter().map(|c| (c.id, c.trim.clone())).collect();
        self.load_clips(clips, group_name, preset, preferred_mode, window, cx);
        self.markers = markers;
        self.editing_group_id = Some(group_id);
        self.group_queue_trims = queue_trims;
        self.mark_group_saved(cx);
    }

    /// Shows the timeline a save wrote to the group, which keeps queue changes made while the
    /// editor was open (see `reconcile_timeline_save_with_group`), and records it as saved.
    pub fn adopt_saved_group_timeline(
        &mut self,
        clips: Vec<MergeClip>,
        markers: Vec<TimelineMarker>,
        cx: &mut Context<Self>,
    ) {
        // The queue now holds exactly these trims, before any keyframe alignment below.
        self.group_queue_trims = clips.iter().map(|c| (c.id, c.trim.clone())).collect();
        if clips != self.clips || markers != self.markers {
            self.pause_playback(cx);
            self.trim_drag = None;
            self.range_in = None;
            self.range_out = None;
            self.clips = clips;
            self.markers = markers;
            // Undo steps describe the timeline before the queue's changes; restoring one
            // could bring back a clip the queue took out of the group.
            self.history.clear();
            let ids: HashSet<QueueItemId> = self.clips.iter().map(|c| c.id).collect();
            self.selected_clip_ids.retain(|id| ids.contains(id));
            if self.selected_clip_id.is_some_and(|id| !ids.contains(&id)) {
                self.selected_clip_id = self.clips.first().map(|c| c.id);
            }
            // Clips the queue added need their visuals and durations.
            self.schedule_clip_visuals(cx);
            self.probe_clips_without_duration(cx);
            self.seek_sequence(self.playhead, false, cx);
        }
        self.mark_group_saved(cx);
        // Trims taken from the queue are unaligned; Stream Copy cuts at keyframes, so show
        // them aligned (the baseline is aligned with them, so this isn't an edit).
        if self.align_stream_copy_trims(None) {
            self.seek_sequence(self.playhead, false, cx);
        }
    }

    /// Records the current timeline as the group's saved state.
    pub fn mark_group_saved(&mut self, cx: &mut Context<Self>) {
        self.group_baseline = self.editing_group_id.map(|_| GroupBaseline {
            clips: self.clips.clone(),
            markers: self.markers.clone(),
            name: self.resolved_stem(cx),
        });
        cx.notify();
    }

    /// True when the opened group has timeline edits that Save to Group hasn't written yet.
    /// Swift's editor edits the group in place; here edits live in the editor until saved.
    pub fn has_unsaved_group_edits(&self, cx: &App) -> bool {
        let (Some(_), Some(base)) = (self.editing_group_id, &self.group_baseline) else {
            return false;
        };
        base.differs_from(&self.clips, &self.markers, &self.resolved_stem(cx))
    }

    /// Asks before leaving with unsaved group edits. Returns true when the caller may go
    /// ahead now; otherwise a Save / Discard / Cancel prompt opens and finishes the intent.
    pub fn request_leave(&mut self, intent: LeaveIntent, cx: &mut Context<Self>) -> bool {
        if !self.has_unsaved_group_edits(cx) {
            self.leave_prompt = None;
            self.pending_load = None;
            return true;
        }
        self.pause_playback(cx);
        self.leave_prompt = Some(intent);
        self.pending_load = None;
        cx.notify();
        false
    }

    /// Runs `load` now, or after the unsaved-edits prompt is answered with Save or Discard.
    pub fn run_after_leave_confirm(&mut self, load: PendingLoad, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_leave(LeaveIntent::Replace, cx) {
            load(self, window, cx);
        } else {
            self.pending_load = Some(load);
        }
    }

    /// The queue group this timeline was opened from, if any.
    pub fn editing_group_id(&self) -> Option<EncodingGroupId> {
        self.editing_group_id
    }

    pub fn leave_prompt_open(&self) -> bool {
        self.leave_prompt.is_some()
    }

    pub fn cancel_leave_prompt(&mut self, cx: &mut Context<Self>) {
        self.leave_prompt = None;
        self.pending_load = None;
        cx.notify();
    }

    /// True once after the prompt saved and continued to another timeline, so the app
    /// keeps the editor open instead of returning to the queue.
    pub fn take_save_continues(&mut self) -> bool {
        std::mem::take(&mut self.save_continues)
    }

    fn emit_group_save(&mut self, cx: &mut Context<Self>) {
        let Some(group_id) = self.editing_group_id else {
            return;
        };
        self.pause_playback(cx);
        let loaded_trims = self
            .group_baseline
            .as_ref()
            .map(|b| {
                b.clips
                    .iter()
                    .map(|c| {
                        let queue = self.group_queue_trims.get(&c.id).unwrap_or(&c.trim).clone();
                        (c.id, LoadedClipTrims { editor: c.trim.clone(), queue })
                    })
                    .collect()
            })
            .unwrap_or_default();
        cx.emit(MergeEvent::SaveGroupEdits {
            group_id,
            clips: self.clips.clone(),
            markers: self.markers.clone(),
            master_name: self.resolved_stem(cx),
            loaded_trims,
        });
    }

    fn finish_leave(&mut self, intent: LeaveIntent, window: &mut Window, cx: &mut Context<Self>) {
        match intent {
            LeaveIntent::Back => {}
            LeaveIntent::Reopen(gid) => cx.emit(MergeEvent::ReopenGroup(gid)),
            LeaveIntent::SyncFromQueue => cx.emit(MergeEvent::RequestSyncFromQueue),
            LeaveIntent::Replace => {
                if let Some(load) = self.pending_load.take() {
                    load(self, window, cx);
                }
            }
        }
    }

    fn resolve_leave_prompt(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(intent) = self.leave_prompt.take() else {
            return;
        };
        if save {
            self.emit_group_save(cx);
            // The app applies the save before it handles what follows; treat the editor as
            // saved now so the continuation doesn't ask again. Back returns to the queue.
            self.save_continues = intent != LeaveIntent::Back;
            self.mark_group_saved(cx);
            self.finish_leave(intent, window, cx);
            cx.notify();
            return;
        }
        // Discard: return to the saved group state so the editor is clean again.
        if let Some(base) = self.group_baseline.clone() {
            self.clips = base.clips;
            self.markers = base.markers;
            self.output_stem_input.update(cx, |input, cx| {
                input.set_value(base.name, window, cx);
            });
            self.history.clear();
            self.editing_marker_idx = None;
            self.range_in = None;
            self.range_out = None;
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            let target = self.playhead.min(StitchingTimeline::total_duration(&self.clips));
            if !self.clips.is_empty() {
                self.seek_sequence(target, false, cx);
            }
        }
        match intent {
            LeaveIntent::Back => cx.emit(MergeEvent::Close),
            other => self.finish_leave(other, window, cx),
        }
        cx.notify();
    }

    pub fn has_clips(&self) -> bool {
        !self.clips.is_empty()
    }

    /// Changes whenever the timeline's clips, trims, markers or opened group change (not on
    /// metadata updates). Lets a late sync check the user hasn't edited the timeline since.
    pub fn timeline_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let clips: Vec<_> = self
            .clips
            .iter()
            .map(|c| (c.id, &c.path, c.trim.start, c.trim.end))
            .collect();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", (&self.editing_group_id, clips, &self.markers)).hash(&mut hasher);
        hasher.finish()
    }

    /// Installs the check for whether the opened group is encoding. Swift disables the
    /// editor while its group converts; here edits and Save to Group are blocked instead.
    ///
    /// The probe runs only while this view renders: the caller usually holds the queue
    /// entity when installing it, so `locked` carries the current state.
    pub fn set_group_lock_probe(
        &mut self,
        locked: bool,
        probe: Option<GroupLockProbe>,
        cx: &mut Context<Self>,
    ) {
        self.group_locked = locked;
        self.group_lock_probe = probe;
        cx.notify();
    }

    /// Called when Save to Group was refused because the group started encoding.
    pub fn notify_group_save_blocked(&mut self, group_name: &str, cx: &mut Context<Self>) {
        self.group_locked = true;
        self.notice = Some(format!(
            "\"{group_name}\" is encoding. Save to Group is available when it finishes."
        ));
        cx.notify();
    }

    /// Switches between a merged sequence (default) and a group whose clips are each saved
    /// as their own file (Swift `StitchingEditorView.mergesClips`).
    pub fn set_merges_clips(&mut self, merges: bool, cx: &mut Context<Self>) {
        self.merges_clips = merges;
        cx.notify();
    }

    /// Sets the "→ name" lines of the open group's clip rows.
    pub fn set_group_output_names(&mut self, names: GroupOutputNames, cx: &mut Context<Self>) {
        self.group_output_names = names;
        cx.notify();
    }

    /// Whether `clip_id` is one of the open group's saved clips, so queue actions (metadata,
    /// fullscreen, move out of group) can find it. Clips added in the editor aren't yet.
    fn is_saved_group_clip(&self, clip_id: QueueItemId) -> bool {
        self.editing_group_id.is_some()
            && self
                .group_baseline
                .as_ref()
                .is_some_and(|b| b.clips.iter().any(|c| c.id == clip_id))
    }

    /// Drops a clip the app moved out of the open group. It leaves the timeline and the saved
    /// baseline together, so other unsaved edits stay unsaved and the move itself isn't one.
    pub fn forget_group_clip(&mut self, clip_id: QueueItemId, cx: &mut Context<Self>) {
        let Some(idx) = self.clips.iter().position(|c| c.id == clip_id) else {
            return;
        };
        self.clips.remove(idx);
        if let Some(base) = self.group_baseline.as_mut() {
            base.forget_clip(clip_id);
        }
        self.group_queue_trims.remove(&clip_id);
        self.group_output_names.per_clip.remove(&clip_id);
        self.selected_clip_ids.remove(&clip_id);
        // Undo steps still hold the clip; restoring one would bring it back into the group.
        self.history.clear();
        self.resync_markers_to_clips();
        self.loaded_clip_index = None;
        self.loaded_clip_path = None;
        let total = StitchingTimeline::total_duration(&self.clips);
        self.playhead = self.playhead.min(total);
        self.selected_clip_id = self
            .clips
            .get(idx.min(self.clips.len().saturating_sub(1)))
            .map(|c| c.id);
        if self.clips.is_empty() {
            self.pause_playback(cx);
            self.current_frame = None;
        } else {
            self.seek_sequence(self.playhead, false, cx);
        }
        cx.notify();
    }

    /// Clip row "Trim": parks the playhead on the clip's first frame and says how to trim it
    /// here. Swift opens the Preview trim sheet; here that sheet would change the group
    /// behind the editor's unsaved copy, so trimming stays in the timeline.
    fn focus_clip_for_trim(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let Some(clip) = self.clips.get(idx) else {
            return;
        };
        let name = clip.file_name();
        self.selected_clip_id = Some(clip.id);
        let offset = StitchingTimeline::clip_offset(&self.clips, idx);
        self.notice = Some(format!(
            "Trim \u{201c}{name}\u{201d}: drag its edges in the timeline, or move the playhead and press I (in) or O (out)."
        ));
        self.seek_sequence(offset + 0.001, false, cx);
    }

    /// Clip row "Move out of group": the app moves the clip and then calls `forget_group_clip`.
    fn move_clip_out_of_group(&mut self, clip_id: QueueItemId, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let Some(group_id) = self.editing_group_id else {
            return;
        };
        let Some(clip) = self.clips.iter().find(|c| c.id == clip_id) else {
            return;
        };
        let trim = clip.trim.clone();
        cx.emit(MergeEvent::MoveClipOutOfGroup {
            group_id,
            clip_id,
            trim,
        });
    }

    /// A clip row's icon button; clicks don't reach the row, which seeks to the clip.
    fn clip_row_icon_button(
        id: String,
        which: AmcIcon,
        tip: &'static str,
        color: Rgba,
        enabled: bool,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(SharedString::from(id))
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(design::radius::PILL)
            .tooltip(design::tooltip(tip))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(!enabled, |el| el.opacity(0.35))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        on_click(this, window, cx);
                    }))
            })
            .when(!enabled, |el| {
                el.on_click(|_, _, cx| cx.stop_propagation())
            })
            .child(icon(which, 13.0, color))
    }

    fn edits_locked(&self) -> bool {
        self.editing_group_id.is_some() && self.group_locked
    }

    /// Returns true (and explains why) when a timeline edit must be refused.
    fn reject_locked_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.edits_locked() {
            return false;
        }
        self.notice = Some("This group is encoding. Timeline editing is disabled until it finishes.".into());
        cx.notify();
        true
    }

    fn sequence_fps(&self) -> f64 {
        self.clips
            .iter()
            .find_map(|c| c.fps.filter(|f| f.is_finite() && *f > 0.0))
            .unwrap_or(self.fps as f64)
    }

    fn ensure_player(&mut self) {
        if self.player.is_some() || self.player_error.is_some() {
            return;
        }
        match MpvPlayer::new() {
            Ok(p) => self.player = Some(Arc::new(Mutex::new(p))),
            Err(e) => self.player_error = Some(e.to_string()),
        }
    }

    fn ensure_render_loop(&mut self, cx: &mut Context<Self>) {
        if self._poll_task.is_none() && self.player.is_some() {
            self.start_render_loop(cx);
        }
    }

    fn start_render_loop(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone() else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let mut idle_ticks = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;

                let (active, should_tick, needs_keep_alive) = this
                    .read_with(cx, |view, _| {
                        let has = !view.clips.is_empty();
                        let loaded = view.loaded_clip_path.is_some();
                        let needs_frame =
                            view.current_frame.is_none() || view.pending_seek_source_time.is_some();
                        (
                            has && loaded,
                            view.is_playing || needs_frame,
                            view.is_playing || needs_frame,
                        )
                    })
                    .unwrap_or((false, false, false));

                if !active {
                    let _ = this.update(cx, |view, _| {
                        view._poll_task = None;
                    });
                    break;
                }

                let p_bg = player.clone();
                let tick = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(p) = p_bg.lock() else {
                            return None;
                        };
                        let state = p.state();
                        let frame = if should_tick || p.has_frame_update() {
                            p.render_bgra(640, 360)
                                .ok()
                                .and_then(mpv_bgra_frame_to_render_image)
                        } else {
                            None
                        };
                        Some((state, frame))
                    })
                    .await;

                let Some((state, frame)) = tick else {
                    continue;
                };

                if !needs_keep_alive && frame.is_none() {
                    idle_ticks = idle_ticks.saturating_add(1);
                    if idle_ticks >= 3 {
                        // Paused and settled with a rendered frame: stop polling so MergeView
                        // consumes 0% CPU while idle or hidden. Next seek/play restarts the loop.
                        let _ = this.update(cx, |view, _| {
                            view._poll_task = None;
                        });
                        break;
                    }
                } else {
                    idle_ticks = 0;
                }

                let update_ok = this.update(cx, |view, cx| {
                    let mut changed = false;
                    if let Some(img) = frame {
                        view.current_frame = Some(img);
                        changed = true;
                    }

                    // Wait until libmpv has finished loading the newly requested clip so stale
                    // position/duration from the previous clip can never prematurely consume the
                    // deferred seek or cascade across cut boundaries.
                    if let Some(target_src) = view.pending_seek_source_time {
                        if state.file_loaded && state.duration > 0.05 {
                            view.pending_seek_source_time = None;
                            if let Some(pl) = &view.player
                                && let Ok(mut p) = pl.lock()
                            {
                                let _ = p.seek_absolute(target_src);
                                let _ = p.set_paused(!view.is_playing);
                                apply_shuttle_rate(&mut p, view.shuttle_speed);
                            }
                        }
                    } else if view.is_playing
                        && state.file_loaded
                        && let Some(idx) = view.loaded_clip_index
                        && let Some(clip) = view.clips.get(idx)
                    {
                        let clip_start = clip.trim_start();
                        let clip_end = clip.trim_end();
                        let offset = StitchingTimeline::clip_offset(&view.clips, idx);
                        let local = (state.position - clip_start).max(0.0);
                        let new_playhead = (offset + local).min(StitchingTimeline::total_duration(&view.clips));
                        if (new_playhead - view.playhead).abs() > 0.01 {
                            view.playhead = new_playhead;
                            changed = true;
                        }
                        // Update and gently decay VU meter peak-hold bars during playback
                        if let Some(meter) = view.clip_audio_meters.get(&clip.path)
                            && let Some(sample) = meter.sample_at(state.position)
                        {
                            view.peak_hold_l_db =
                                (view.peak_hold_l_db - 0.6).max(sample.left_peak_db);
                            view.peak_hold_r_db =
                                (view.peak_hold_r_db - 0.6).max(sample.right_peak_db);
                        }

                        // Loop within selected range if active and loop_enabled
                        let total_seq = StitchingTimeline::total_duration(&view.clips);
                        if view.loop_enabled
                            && let Some((r_start, r_end)) =
                                normalized_range(view.range_in, view.range_out, total_seq)
                            && new_playhead >= r_end - 0.04
                        {
                            view.seek_sequence(r_start, true, cx);
                            changed = true;
                        } else if view.shuttle_speed < 0.0 {
                            // Reverse shuttle: step back across cuts into the previous clip's end.
                            if state.position <= clip_start + 0.04 {
                                if idx > 0 {
                                    let prev = &view.clips[idx - 1];
                                    let frame = prev.fps.filter(|f| *f > 0.0).map_or(0.04, |f| 1.0 / f);
                                    let prev_end = offset - frame.min(prev.effective_duration() / 2.0);
                                    view.seek_sequence(prev_end, true, cx);
                                } else {
                                    view.pause_playback(cx);
                                    view.playhead = 0.0;
                                }
                                changed = true;
                            }
                        } else {
                            // Advance seamlessly across cut boundary at clip trim_end or end of source file
                            let reached_end = state.position >= clip_end - 0.04
                                || (state.duration > 0.05 && state.position >= state.duration - 0.04);
                            if reached_end {
                                if idx + 1 < view.clips.len() {
                                    let next_offset =
                                        StitchingTimeline::clip_offset(&view.clips, idx + 1);
                                    view.seek_sequence(next_offset + 0.001, true, cx);
                                    changed = true;
                                } else if view.loop_enabled {
                                    view.seek_sequence(0.0, true, cx);
                                    changed = true;
                                } else {
                                    view.pause_playback(cx);
                                    view.playhead = total_seq;
                                    changed = true;
                                }
                            }
                        }
                    }

                    if changed {
                        cx.notify();
                    }
                });

                if update_ok.is_err() {
                    break;
                }
            }
        });
        self._poll_task = Some(task);
    }

    fn seek_sequence(&mut self, seq_time: f64, keep_playing: bool, cx: &mut Context<Self>) {
        let total = StitchingTimeline::total_duration(&self.clips);
        let clamped = seq_time.clamp(0.0, total);
        self.playhead = clamped;

        let Some(loc) = StitchingTimeline::location_at(&self.clips, clamped) else {
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            cx.notify();
            return;
        };

        self.selected_clip_id = Some(loc.clip_id);
        let clip_path = self.clips[loc.clip_index].path.clone();
        let need_load = self.loaded_clip_path.as_ref() != Some(&clip_path);
        self.loaded_clip_index = Some(loc.clip_index);
        self.loaded_clip_path = Some(clip_path.clone());
        self.is_playing = keep_playing;

        self.ensure_player();
        if let Some(player) = &self.player
            && let Ok(mut p) = player.lock()
        {
            if need_load {
                self.current_frame = None;
                self.pending_seek_source_time = Some(loc.source_time);
                let _ = p.load_file_at(&clip_path, Some(loc.source_time));
                let _ = p.set_paused(true);
                if self.meter_stream.is_some() {
                    let _ = p.set_audio_track(self.preview_audio_track_for(&clip_path));
                }
            } else {
                self.pending_seek_source_time = None;
                let _ = p.seek_absolute(loc.source_time);
                let _ = p.set_paused(!keep_playing);
                apply_shuttle_rate(&mut p, self.shuttle_speed);
            }
        }
        self.ensure_render_loop(cx);
        cx.notify();
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        if self.is_playing {
            self.pause_playback(cx);
        } else {
            let total = StitchingTimeline::total_duration(&self.clips);
            let start_pos = if self.playhead >= total - 0.05 {
                0.0
            } else {
                self.playhead
            };
            self.shuttle_speed = 1.0;
            self.seek_sequence(start_pos, true, cx);
        }
    }

    fn shuttle(&mut self, direction: i32, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        if direction == 0 {
            self.pause_playback(cx);
            return;
        }
        // Swift's shuttle: L speeds forward play up by 0.5× (to 8×); J plays backwards and
        // each press adds 1× (to −8×). Either key from the other direction starts at 1×.
        if direction > 0 {
            self.shuttle_speed = if self.is_playing && self.shuttle_speed > 0.0 {
                (self.shuttle_speed + 0.5).min(8.0)
            } else {
                1.0
            };
            self.seek_sequence(self.playhead, true, cx);
        } else {
            let speed = if self.is_playing && self.shuttle_speed < 0.0 {
                (self.shuttle_speed - 1.0).max(-8.0)
            } else {
                -1.0
            };
            if self.playhead <= 0.0 {
                self.pause_playback(cx);
                return;
            }
            self.shuttle_speed = speed;
            self.seek_sequence(self.playhead, true, cx);
        }
    }

    fn step_sequence(&mut self, delta_secs: f64, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        self.pause_playback(cx);
        self.seek_sequence(self.playhead + delta_secs, false, cx);
    }

    fn jump_cut(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        let mut cuts = vec![0.0];
        let mut acc = 0.0;
        for c in &self.clips {
            acc += c.effective_duration();
            cuts.push(acc);
        }
        let target = if forward {
            cuts.into_iter()
                .find(|&t| t > self.playhead + 0.05)
                .unwrap_or(acc)
        } else {
            cuts.into_iter()
                .rev()
                .find(|&t| t < self.playhead - 0.05)
                .unwrap_or(0.0)
        };
        self.seek_sequence(target, self.is_playing, cx);
    }

    // ── NON-DESTRUCTIVE TIMELINE EDITS ──────────────────────────────────────────

    fn split_at_playhead(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let mut split_time = self.playhead;
        if self.is_stream_copy()
            && let Some(loc) = StitchingTimeline::location_at(&self.clips, self.playhead)
        {
            // Stream Copy splits on the nearest keyframe inside the clip (Swift splitAtPlayhead).
            let clip = &self.clips[loc.clip_index];
            let frame = StitchingTimeline::clip_frame_rate(clip).map_or(0.01, |r| 1.0 / r);
            let (lo, hi) = (clip.trim_start() + frame, clip.trim_end() - frame);
            match StitchingTimeline::resolve_stream_copy_edit(
                loc.source_time,
                lo,
                hi,
                self.clip_keyframes.get(&clip.path),
            ) {
                StreamCopyEdit::Keyframe(point) => split_time = self.playhead + point - loc.source_time,
                StreamCopyEdit::NoKeyframe => {
                    self.notice = Some("There's no keyframe inside this clip to split on.".into());
                    cx.notify();
                    return;
                }
                StreamCopyEdit::FrameFallback | StreamCopyEdit::NeedsScan => {}
            }
        }
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        if let Some(new_id) = StitchingTimeline::split_at(&mut self.clips, split_time) {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.align_stream_copy_trims(None);
            self.resync_markers_to_clips();
            self.selected_clip_id = Some(new_id);
            self.playhead = split_time;
            self.notice = Some(format!(
                "Split clip at {}",
                format_timecode(self.playhead, self.sequence_fps())
            ));
            self.seek_sequence(self.playhead, false, cx);
        } else {
            self.notice = Some("Move the playhead away from a clip edge to split.".into());
            cx.notify();
        }
    }

    fn ripple_trim_at_playhead(&mut self, trim_start: bool, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        let old_loc = StitchingTimeline::location_at(&self.clips, self.playhead);
        let trimmed = if self.is_stream_copy() {
            old_loc.as_ref().and_then(|loc| {
                let clip = &mut self.clips[loc.clip_index];
                StitchingTimeline::trim_edge_stream_copy(
                    clip,
                    trim_start,
                    loc.source_time,
                    self.clip_keyframes.get(&clip.path),
                )
                .then_some(clip.id)
            })
        } else {
            StitchingTimeline::ripple_trim(&mut self.clips, self.playhead, trim_start)
        };
        if let Some(clip_id) = trimmed {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.resync_markers_to_clips();
            self.selected_clip_id = Some(clip_id);
            let new_playhead = if trim_start {
                old_loc.map(|l| l.clip_offset).unwrap_or(0.0)
            } else {
                self.playhead.min(StitchingTimeline::total_duration(&self.clips))
            };
            self.notice = Some(if trim_start {
                "Ripple-trimmed clip In point to playhead.".into()
            } else {
                "Ripple-trimmed clip Out point to playhead.".into()
            });
            self.seek_sequence(new_playhead, false, cx);
        } else {
            self.notice = Some("Playhead is already at the trim boundary.".into());
            cx.notify();
        }
    }

    fn begin_trim_drag(&mut self, clip_id: QueueItemId, start: bool, x: Pixels, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let Some(clip) = self.clips.iter().find(|c| c.id == clip_id) else {
            return;
        };
        if clip.source_duration.is_none() {
            self.notice = Some("This clip's duration is still loading; trim it when it's ready.".into());
            cx.notify();
            return;
        }
        let origin_value = if start { clip.trim_start() } else { clip.trim_end() };
        let width = f64::from(f32::from(self.timeline_bounds.get().size.width)).max(1.0);
        let total = StitchingTimeline::total_duration(&self.clips).max(0.01);
        self.pause_playback(cx);
        self.selected_clip_ids.clear();
        self.selected_clip_id = Some(clip_id);
        self.trim_drag = Some(TrimDrag {
            clip_id,
            start,
            origin_value,
            origin_x: x,
            secs_per_px: total / width,
            before_clips: self.clips.clone(),
            before_markers: self.markers.clone(),
        });
        cx.notify();
    }

    fn update_trim_drag(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &self.trim_drag else {
            return;
        };
        let value = drag.origin_value + f64::from(f32::from(x - drag.origin_x)) * drag.secs_per_px;
        let (clip_id, start) = (drag.clip_id, drag.start);
        let Some(idx) = self.clips.iter().position(|c| c.id == clip_id) else {
            return;
        };
        let changed = if self.is_stream_copy() {
            let index = self.clip_keyframes.get(&self.clips[idx].path);
            StitchingTimeline::trim_edge_stream_copy(&mut self.clips[idx], start, value, index)
        } else {
            StitchingTimeline::trim_edge(&mut self.clips[idx], start, value)
        };
        if !changed {
            return;
        }
        // Re-anchor markers from the pre-drag set so trimming back restores them.
        if let Some(drag) = &self.trim_drag {
            self.markers = drag.before_markers.clone();
        }
        self.resync_markers_to_clips();
        // Show the frame at the dragged edge (the last kept frame for an out-point).
        let clip = &self.clips[idx];
        let offset = StitchingTimeline::clip_offset(&self.clips, idx);
        let frame = StitchingTimeline::clip_frame_rate(clip).map_or(0.01, |r| 1.0 / r);
        let seq = if start {
            offset
        } else {
            (offset + clip.effective_duration() - frame).max(offset)
        };
        self.seek_sequence(seq, false, cx);
    }

    fn finish_trim_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.trim_drag.take() else {
            return;
        };
        // Keyframes that arrived mid-drag apply now.
        if let Some(path) = self.clips.iter().find(|c| c.id == drag.clip_id).map(|c| c.path.clone()) {
            self.align_stream_copy_trims(Some(&path));
        }
        if self.clips != drag.before_clips || self.markers != drag.before_markers {
            self.history
                .push_snapshot_with_markers(&drag.before_clips, &drag.before_markers);
        }
        cx.notify();
    }

    /// Timecode ruler above the timeline (Swift `timeline` ruler canvas): labels about every
    /// 115 px at 2/5/10 steps, showing the merged file's timecode, or relative time when
    /// each clip is saved as its own file. Click or drag it to scrub.
    fn render_timeline_ruler(
        &self,
        total: f64,
        fps: f64,
        min_width: f32,
        output_start_tc: Option<&str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let measured = f32::from(self.timeline_bounds.get().size.width);
        let width = if measured > 1.0 {
            measured
        } else if self.timeline_zoom > 1.01 {
            min_width
        } else {
            760.0
        };
        let interval = ruler_interval(total, width as f64);
        let count = ((total / interval).floor() as usize).min(1000);
        let start_tc = output_start_tc.filter(|_| self.merges_clips);
        let label = |t: f64| match start_tc {
            Some(tc) => amc_core::offset_timecode_by_seconds(tc, t, fps).unwrap_or_else(|| format_timecode(t, fps)),
            None => format_timecode(t, fps),
        };
        let bounds_down = self.timeline_bounds.clone();
        let bounds_move = self.timeline_bounds.clone();
        let seek_at = |bounds: Bounds<Pixels>, x: Pixels, total: f64| {
            let w = f32::from(bounds.size.width).max(1.0);
            ((f32::from(x - bounds.origin.x) / w).clamp(0.0, 1.0) as f64) * total
        };
        div()
            .id("tl-ruler")
            .w(if self.timeline_zoom > 1.01 {
                px(min_width).into()
            } else {
                Length::Definite(relative(1.0))
            })
            .h(px(18.0))
            .relative()
            .cursor_pointer()
            .border_b(design::HAIRLINE)
            .border_color(design::ring::SUBTLE)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.focus_handle.focus(window, cx);
                    let total = StitchingTimeline::total_duration(&this.clips);
                    this.scrub_dragging = true;
                    this.seek_sequence(seek_at(bounds_down.get(), ev.position.x, total), this.is_playing, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if !this.scrub_dragging {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.scrub_dragging = false;
                    cx.notify();
                    return;
                }
                let total = StitchingTimeline::total_duration(&this.clips);
                this.seek_sequence(seek_at(bounds_move.get(), ev.position.x, total), false, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.scrub_dragging) {
                        cx.notify();
                    }
                }),
            )
            .children((0..=count).map(|i| {
                let t = i as f64 * interval;
                let frac = (t / total.max(0.01)).clamp(0.0, 1.0) as f32;
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(frac))
                    .flex()
                    .items_end()
                    .child(div().w(px(1.0)).h(px(6.0)).bg(rgba(0xffffff55)))
                    .child(
                        div()
                            .pl(px(3.0))
                            .pb(px(3.0))
                            .text_size(px(10.0))
                            .text_color(rgba(0xffffff99))
                            .whitespace_nowrap()
                            .child(label(t)),
                    )
            }))
    }

    /// A grip on a clip's left or right edge that trims it by dragging.
    fn trim_handle(clip_id: QueueItemId, start: bool, active: bool, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!(
                "tl-trim-{}-{clip_id}",
                if start { "in" } else { "out" }
            )))
            .absolute()
            .top_0()
            .bottom_0()
            .when(start, |el| el.left_0())
            .when(!start, |el| el.right_0())
            .w(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_ew_resize()
            .when(active, |el| el.bg(rgba(0xffffff33)))
            .hover(|s| s.bg(rgba(0xffffff26)))
            .child(
                div()
                    .w(px(2.0))
                    .h(px(22.0))
                    .rounded(px(1.0))
                    .bg(rgba(0xffffffcc)),
            )
            .tooltip(design::tooltip(if start {
                "Drag to trim the start"
            } else {
                "Drag to trim the end"
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus_handle.focus(window, cx);
                    this.begin_trim_drag(clip_id, start, ev.position.x, cx);
                }),
            )
    }

    fn reset_selected_trim(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let Some(id) = self.selected_clip_id else {
            return;
        };
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        if StitchingTimeline::reset_trim(&mut self.clips, id) {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.resync_markers_to_clips();
            self.notice = Some("Reset clip trim to full duration.".into());
            self.seek_sequence(self.playhead, false, cx);
        }
    }

    fn remove_clip(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        if idx >= self.clips.len() {
            return;
        }
        self.history
            .push_snapshot_with_markers(&self.clips, &self.markers);
        self.clips.remove(idx);
        self.resync_markers_to_clips();
        self.loaded_clip_index = None;
        self.loaded_clip_path = None;
        let total = StitchingTimeline::total_duration(&self.clips);
        self.playhead = self.playhead.min(total);
        self.selected_clip_id = self
            .clips
            .get(idx.min(self.clips.len().saturating_sub(1)))
            .map(|c| c.id);
        if self.clips.is_empty() {
            self.pause_playback(cx);
            self.current_frame = None;
        } else {
            self.seek_sequence(self.playhead, false, cx);
        }
        cx.notify();
    }

    fn move_clip(&mut self, from_idx: usize, to_idx: usize, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        if StitchingTimeline::move_clip(&mut self.clips, from_idx, to_idx) {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.resync_markers_to_clips();
            self.loaded_clip_index = None;
            let new_offset = StitchingTimeline::clip_offset(&self.clips, to_idx);
            self.seek_sequence(new_offset, false, cx);
        }
    }

    /// Moves dragged clips into the gap before `boundary` as one undo step.
    fn move_clips_to(&mut self, ids: &[QueueItemId], boundary: usize, cx: &mut Context<Self>) {
        self.clip_drop_target = None;
        if self.reject_locked_edit(cx) {
            return;
        }
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        if StitchingTimeline::move_selection(&mut self.clips, ids, boundary) {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.resync_markers_to_clips();
            self.loaded_clip_index = None;
            let first = self.clips.iter().position(|c| ids.contains(&c.id)).unwrap_or(0);
            let new_offset = StitchingTimeline::clip_offset(&self.clips, first);
            self.seek_sequence(new_offset, false, cx);
        } else {
            cx.notify();
        }
    }

    fn undo_edit(&mut self, cx: &mut Context<Self>) {
        if self.trim_drag.is_some() || self.reject_locked_edit(cx) {
            return;
        }
        if self.history.undo_with_markers(&mut self.clips, &mut self.markers) {
            self.align_stream_copy_trims(None);
            self.editing_marker_idx = None;
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            self.notice = Some("Undid timeline edit.".into());
            self.seek_sequence(
                self.playhead.min(StitchingTimeline::total_duration(&self.clips)),
                false,
                cx,
            );
        }
    }

    fn redo_edit(&mut self, cx: &mut Context<Self>) {
        if self.trim_drag.is_some() || self.reject_locked_edit(cx) {
            return;
        }
        if self.history.redo_with_markers(&mut self.clips, &mut self.markers) {
            self.align_stream_copy_trims(None);
            self.editing_marker_idx = None;
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            self.notice = Some("Redid timeline edit.".into());
            self.seek_sequence(
                self.playhead.min(StitchingTimeline::total_duration(&self.clips)),
                false,
                cx,
            );
        }
    }

    fn set_range_in(&mut self, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        let point = self.snap_range_time(self.playhead);
        self.range_in = Some(point);
        if let Some(out_t) = self.range_out
            && out_t <= point + 0.05
        {
            self.range_out = None;
        }
        self.notice = Some(format!(
            "Marked Range In at {}",
            format_timecode(point, self.sequence_fps())
        ));
        cx.notify();
    }

    fn set_range_out(&mut self, cx: &mut Context<Self>) {
        if self.clips.is_empty() {
            return;
        }
        let point = self.snap_range_time(self.playhead);
        self.range_out = Some(point);
        if self.range_in.is_none() {
            self.range_in = Some(0.0);
        }
        self.notice = Some(format!(
            "Marked Range Out at {}",
            format_timecode(point, self.sequence_fps())
        ));
        cx.notify();
    }

    fn clear_range(&mut self, cx: &mut Context<Self>) {
        self.range_in = None;
        self.range_out = None;
        cx.notify();
    }

    fn delete_selected_range(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let total = StitchingTimeline::total_duration(&self.clips);
        let Some((start, end)) = normalized_range(self.range_in, self.range_out, total) else {
            self.notice = Some("Mark both Range In ([) and Range Out (]) before deleting a range.".into());
            cx.notify();
            return;
        };
        // Snap again in case keyframes arrived after the range was marked.
        let (start, end) = (self.snap_range_time(start), self.snap_range_time(end));
        let before_clips = self.clips.clone();
        let before_markers = self.markers.clone();
        if StitchingTimeline::delete_sequence_range(&mut self.clips, start, end) {
            self.history
                .push_snapshot_with_markers(&before_clips, &before_markers);
            self.resync_markers_to_clips();
            self.range_in = None;
            self.range_out = None;
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            let new_total = StitchingTimeline::total_duration(&self.clips);
            let target = start.min(new_total);
            self.notice = Some(format!(
                "Ripple-deleted range {} ({} → {}).",
                format_duration(end - start),
                format_timecode(start, self.sequence_fps()),
                format_timecode(end, self.sequence_fps()),
            ));
            if self.clips.is_empty() {
                self.pause_playback(cx);
                self.current_frame = None;
                self.playhead = 0.0;
                self.selected_clip_id = None;
                cx.notify();
            } else {
                self.seek_sequence(target, false, cx);
            }
        } else {
            self.notice = Some("Selected range could not be deleted.".into());
            cx.notify();
        }
    }

    fn resync_markers_to_clips(&mut self) {
        let clips = &self.clips;
        self.markers.retain_mut(|m| m.resync_to_clips(clips));
    }

    fn delete_selected_clips(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        if self.clips.is_empty() {
            return;
        }
        let mut to_remove: HashSet<QueueItemId> = self.selected_clip_ids.clone();
        if to_remove.is_empty()
            && let Some(id) = self.selected_clip_id
        {
            to_remove.insert(id);
        }
        if to_remove.is_empty() {
            return;
        }
        self.history
            .push_snapshot_with_markers(&self.clips, &self.markers);
        let removed_count = self.clips.iter().filter(|c| to_remove.contains(&c.id)).count();
        self.clips.retain(|c| !to_remove.contains(&c.id));
        self.selected_clip_ids.clear();
        self.selected_clip_id = self.clips.first().map(|c| c.id);
        self.resync_markers_to_clips();
        self.notice = Some(format!("Removed {removed_count} clip(s) from timeline."));
        if self.clips.is_empty() {
            self.pause_playback(cx);
            self.loaded_clip_index = None;
            self.loaded_clip_path = None;
            self.current_frame = None;
            self.playhead = 0.0;
            cx.notify();
        } else {
            let target = self
                .playhead
                .min(StitchingTimeline::total_duration(&self.clips));
            self.seek_sequence(target, false, cx);
        }
    }

    fn reset_all_trims(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let targets: HashSet<QueueItemId> = if !self.selected_clip_ids.is_empty() {
            self.selected_clip_ids.clone()
        } else {
            self.clips.iter().map(|c| c.id).collect()
        };
        let any_trimmed = self
            .clips
            .iter()
            .any(|c| targets.contains(&c.id) && (c.trim.start.is_some() || c.trim.end.is_some()));
        if !any_trimmed {
            return;
        }
        self.history
            .push_snapshot_with_markers(&self.clips, &self.markers);
        for c in &mut self.clips {
            if targets.contains(&c.id) {
                c.trim = TrimPlan::default();
            }
        }
        self.resync_markers_to_clips();
        self.notice = Some(if !self.selected_clip_ids.is_empty() {
            format!("Reset trims on {} selected clip(s).", self.selected_clip_ids.len())
        } else {
            "Reset trims on all timeline clips.".into()
        });
        cx.notify();
    }

    fn sort_clips(&mut self, mode: u8, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        if self.clips.len() < 2 {
            return;
        }
        self.history
            .push_snapshot_with_markers(&self.clips, &self.markers);
        let mtime_of = |p: &std::path::Path| -> u64 {
            std::fs::metadata(p)
                .ok()
                .and_then(|m| m.created().ok().or_else(|| m.modified().ok()))
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        match mode {
            0 => self.clips.sort_by(|a, b| {
                a.file_name()
                    .to_ascii_lowercase()
                    .cmp(&b.file_name().to_ascii_lowercase())
            }),
            1 => self.clips.sort_by(|a, b| {
                b.file_name()
                    .to_ascii_lowercase()
                    .cmp(&a.file_name().to_ascii_lowercase())
            }),
            2 => self
                .clips
                .sort_by(|a, b| a.effective_duration().total_cmp(&b.effective_duration())),
            3 => self.clips.sort_by_key(|a| mtime_of(&a.path)),
            _ => self
                .clips
                .sort_by_key(|a| std::cmp::Reverse(mtime_of(&a.path))),
        }
        self.resync_markers_to_clips();
        self.loaded_clip_index = None;
        self.loaded_clip_path = None;
        self.notice = Some(match mode {
            0 => "Sorted timeline clips A → Z.".into(),
            1 => "Sorted timeline clips Z → A.".into(),
            2 => "Sorted timeline clips by duration.".into(),
            3 => "Sorted timeline clips by date (oldest first).".into(),
            _ => "Sorted timeline clips by date (newest first).".into(),
        });
        let target = self
            .playhead
            .min(StitchingTimeline::total_duration(&self.clips));
        self.seek_sequence(target, false, cx);
        cx.notify();
    }

    /// Adds a marker at the playhead, or opens the note editor if a marker already exists on
    /// the exact same frame (Swift `StitchingEditorView.addMarker` parity).
    fn add_or_edit_marker_at_playhead(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        // Only merged files carry markers (Swift ignores M when each clip is its own file).
        if self.clips.is_empty() || !self.merges_clips {
            return;
        }
        let frame_tol = (0.5 / self.sequence_fps().max(1.0)).max(0.015);
        if let Some(existing_idx) = self
            .markers
            .iter()
            .position(|m| (m.sequence_time - self.playhead).abs() <= frame_tol)
        {
            self.editing_marker_idx = Some(existing_idx);
            let cur = self.markers[existing_idx].label.clone();
            if let Some(win) = window {
                self.marker_label_input.update(cx, |inp, cx| {
                    inp.set_value(cur, win, cx);
                    inp.focus(win, cx);
                });
            }
            self.notice = Some(format!(
                "Editing existing marker at {}",
                format_timecode(self.playhead, self.sequence_fps())
            ));
            cx.notify();
            return;
        }
        self.history
            .push_snapshot_with_markers(&self.clips, &self.markers);
        let n = self.markers.len() + 1;
        let marker = if let Some(loc) = StitchingTimeline::location_at(&self.clips, self.playhead) {
            TimelineMarker::anchored(loc.clip_id, loc.source_time, self.playhead, format!("Marker {n}"))
        } else {
            TimelineMarker::new(self.playhead, format!("Marker {n}"))
        };
        self.markers.push(marker);
        self.notice = Some(format!(
            "Added Marker {n} at {}",
            format_timecode(self.playhead, self.sequence_fps())
        ));
        cx.notify();
    }

    fn export_nle_project(&mut self, fmt: amc_nle::NleExportFormat, cx: &mut Context<Self>) {
        if self.clips.is_empty() && self.markers.is_empty() {
            self.notice = Some("Add clips or markers before exporting.".into());
            cx.notify();
            return;
        }
        let stem = self.resolved_stem(cx);
        let fps = self.sequence_fps();
        let first_dims = self.clips.first().and_then(|c| c.dimensions);
        let (width, height) = self.resolution.dimensions(first_dims);
        let clips = self.clips.clone();
        let markers = self.markers.clone();
        let transition = self.transition;
        let ext = fmt.extension();
        let default_name = if clips.is_empty() {
            format!("{stem}_markers.{ext}")
        } else {
            format!("{stem}.{ext}")
        };
        let default_dir = self.output_dir.clone();
        let label = fmt.label();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .add_filter(label, &[ext])
                        .set_directory(&default_dir)
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(out) = picked {
                let out_bg = out.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let input = amc_nle::NleTimelineInput {
                            title: &stem,
                            fps,
                            width,
                            height,
                            clips: &clips,
                            markers: &markers,
                            transition,
                        };
                        amc_nle::export_nle_timeline(&input, fmt, &out_bg)
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.notice = Some(match res {
                        Ok(rep) => format!(
                            "Exported {label} ({} clip(s), {} marker(s)) → {}",
                            rep.video_clips.max(rep.audio_clips),
                            rep.markers,
                            out.display()
                        ),
                        Err(e) => format!("Failed to export {label}: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn export_markers(&mut self, fmt: amc_core::MarkerExportFormat, cx: &mut Context<Self>) {
        if self.clips.is_empty() && self.markers.is_empty() {
            self.notice = Some("Add clips or markers before exporting.".into());
            cx.notify();
            return;
        }
        let stem = self.resolved_stem(cx);
        let fps = self.sequence_fps();
        let content = amc_core::export_timeline_markers(
            &self.clips,
            &self.markers,
            self.transition,
            &stem,
            fps,
            fmt,
        );
        let ext = fmt.extension();
        let default_name = format!("{stem}_markers.{ext}");
        let default_dir = self.output_dir.clone();
        let label = fmt.label();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_directory(&default_dir)
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(out) = picked {
                let out_bg = out.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { std::fs::write(&out_bg, content) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.notice = Some(match res {
                        Ok(()) => format!("Exported {label} → {}", out.display()),
                        Err(e) => format!("Failed to write markers: {e}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn add_clips_from_disk(&mut self, cx: &mut Context<Self>) {
        if self.reject_locked_edit(cx) {
            return;
        }
        let ffprobe = self.binaries.ffprobe.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Add Clips to Timeline Editor")
                        .pick_files()
                })
                .await;

            let Some(paths) = picked else { return };
            let probed: Vec<MergeClip> = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| {
                            let meta = ffprobe
                                .as_deref()
                                .and_then(|p| probe_file(p, &path).ok());
                            MergeClip::from_metadata(
                                Uuid::new_v4(),
                                path,
                                TrimPlan::default(),
                                meta.as_ref(),
                            )
                        })
                        .collect()
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let was_empty = view.clips.is_empty();
                view.history.push_snapshot_with_markers(&view.clips, &view.markers);
                view.clips.extend(probed);
                view.schedule_clip_visuals(cx);
                if was_empty && !view.clips.is_empty() {
                    view.seek_sequence(0.0, false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolved_stem(&self, cx: &App) -> String {
        let raw_stem = self.output_stem_input.read(cx).value().trim().to_string();
        if raw_stem.is_empty() {
            "merged_timeline".to_string()
        } else {
            raw_stem.replace(['/', '\\'], "_")
        }
    }

    fn preview_output_path(&self, mode: MergeMode, cx: &App) -> PathBuf {
        let stem = self.resolved_stem(cx);
        let ext = match mode {
            MergeMode::StreamCopy => self
                .clips
                .first()
                .and_then(|c| c.path.extension())
                .and_then(|e| e.to_str())
                .unwrap_or("mp4")
                .to_string(),
            MergeMode::Reencode => self.preset.output_extension(&self.preset_options, None),
        };
        self.output_dir.join(format!("{stem}.{ext}"))
    }

    fn resolved_output_path(&self, cx: &App) -> PathBuf {
        self.resolved_output_path_for_mode(self.mode, cx)
    }

    fn resolved_output_path_for_mode(&self, mode: MergeMode, cx: &App) -> PathBuf {
        let stem = self.resolved_stem(cx);
        let ext = match mode {
            MergeMode::StreamCopy => self
                .clips
                .first()
                .and_then(|c| c.path.extension())
                .and_then(|e| e.to_str())
                .unwrap_or("mp4")
                .to_string(),
            MergeMode::Reencode => self.preset.output_extension(&self.preset_options, None),
        };
        let base = self.output_dir.join(format!("{stem}.{ext}"));
        if !base.exists() {
            return base;
        }
        for n in 2..10_000u32 {
            let cand = self.output_dir.join(format!("{stem}_{n}.{ext}"));
            if !cand.exists() {
                return cand;
            }
        }
        base
    }

    fn total_duration(&self) -> f64 {
        let plan = MergePlan {
            clips: self.clips.clone(),
            mode: self.mode,
            resolution: self.resolution,
            transition: self.transition,
            fps: self.fps,
            output_path: PathBuf::new(),
            preset: self.preset,
        };
        plan.total_duration()
    }

    fn start_merge(&mut self, cx: &mut Context<Self>) {
        if self.is_merging {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found. Configure it in Settings → Binaries.".into());
            cx.notify();
            return;
        };
        if self.clips.is_empty() {
            self.notice = Some("Add at least 1 clip to export the timeline.".into());
            cx.notify();
            return;
        }

        self.pause_playback(cx);

        let output_path = self.resolved_output_path(cx);
        let plan = MergePlan {
            clips: self.clips.clone(),
            mode: self.mode,
            resolution: self.resolution,
            transition: self.transition,
            fps: self.fps,
            output_path: output_path.clone(),
            preset: self.preset,
        };
        let bmx = self.binaries.bmxtranswrap.clone();
        let options = self.preset_options.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let source_paths: Vec<PathBuf> = self.clips.iter().map(|c| c.path.clone()).collect();
        let media_duration_secs = Some(plan.total_duration()).filter(|&d| d > 0.0);
        let preset_name = match self.mode {
            MergeMode::StreamCopy => "Merge (Stream Copy)".to_string(),
            MergeMode::Reencode => format!("Merge ({})", self.preset.resolved_display_name(&options)),
        };
        let started_at = std::time::Instant::now();

        self.is_merging = true;
        self.progress = 0.0;
        self.speed_label = None;
        self.eta_label = None;
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        self.last_output = None;
        cx.notify();

        let run_opts = MergeRunOptions {
            native_mxf_trimmed_merge: self.native_mxf_trimmed_merge,
            export_stitch_markers: self.export_stitch_markers,
            ignore_stitch_timecode_trim_offset: self.ignore_stitch_timecode_trim_offset,
            markers: self.markers.clone(),
            replace_existing_chapters: self.replace_existing_chapters,
        };

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                run_merge_reporting(
                    &ffmpeg,
                    bmx.as_deref(),
                    &plan,
                    &options,
                    &run_opts,
                    worker_cancel,
                    |prog| {
                        let _ = tx.send(prog);
                    },
                )
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            view.progress = p.fraction;
                            view.speed_label = p.speed_label();
                            view.eta_label = p.eta_label();
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                view.is_merging = false;
                view.cancel_flag = None;
                match result {
                    Ok(merge_notice) => {
                        view.progress = 1.0;
                        view.eta_label = None;
                        view.last_output = Some(output_path.clone());
                        // e.g. an MXF merge that fell back to FFmpeg without camera metadata.
                        view.notice = merge_notice;
                        cx.emit(MergeEvent::Completed {
                            output_path,
                            source_paths,
                            preset_name,
                            media_duration_secs,
                            encode_duration_secs: started_at.elapsed().as_secs_f64(),
                        });
                    }
                    Err(MergeError::Conversion(amc_media::ConversionError::Cancelled)) => {
                        view.notice = Some("Merge cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_conformance_merge(&mut self, cx: &mut Context<Self>) {
        if self.is_merging {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found. Configure it in Settings → Binaries.".into());
            cx.notify();
            return;
        };
        if self.clips.len() < 2 {
            self.notice = Some("Add at least 2 clips to run Conformance Merge.".into());
            cx.notify();
            return;
        }

        self.pause_playback(cx);

        let ref_idx = if self.conformance_dialog_ref_idx < self.clips.len() {
            self.conformance_dialog_ref_idx
        } else {
            self.selected_clip_id
                .and_then(|sel| self.clips.iter().position(|c| c.id == sel))
                .unwrap_or(0)
        };
        // Conformance Merge always outputs a lossless StreamCopy mux in the reference clip's container.
        let stem = self.resolved_stem(cx);
        let ref_ext = self
            .clips
            .get(ref_idx)
            .or_else(|| self.clips.first())
            .and_then(|c| c.path.extension())
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");
        let output_path = {
            let base = self.output_dir.join(format!("{stem}.{ref_ext}"));
            if !base.exists() {
                base
            } else {
                (2..10_000u32)
                    .map(|n| self.output_dir.join(format!("{stem}_{n}.{ref_ext}")))
                    .find(|p| !p.exists())
                    .unwrap_or(base)
            }
        };
        let plan = MergePlan {
            clips: self.clips.clone(),
            mode: MergeMode::StreamCopy,
            resolution: self.resolution,
            transition: MergeTransition::Cut,
            fps: self.fps,
            output_path: output_path.clone(),
            preset: self.preset,
        };
        let bmx = self.binaries.bmxtranswrap.clone();
        let options = self.preset_options.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let source_paths: Vec<PathBuf> = self.clips.iter().map(|c| c.path.clone()).collect();
        let media_duration_secs = Some(plan.total_duration()).filter(|&d| d > 0.0);
        self.conformance_dialog_step = None;
        let started_at = std::time::Instant::now();
        let run_opts = MergeRunOptions {
            native_mxf_trimmed_merge: self.native_mxf_trimmed_merge,
            export_stitch_markers: self.export_stitch_markers,
            ignore_stitch_timecode_trim_offset: self.ignore_stitch_timecode_trim_offset,
            markers: self.markers.clone(),
            replace_existing_chapters: self.replace_existing_chapters,
        };

        self.is_merging = true;
        self.progress = 0.0;
        self.speed_label = None;
        self.eta_label = None;
        self.cancel_flag = Some(cancel.clone());
        self.notice = Some("Conforming mismatched clips to reference format…".into());
        self.last_output = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                run_conformance_merge_with_options(
                    &ffmpeg,
                    bmx.as_deref(),
                    &plan,
                    ref_idx,
                    &options,
                    &run_opts,
                    worker_cancel,
                    |prog| {
                        let _ = tx.send(prog);
                    },
                )
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            view.progress = p.fraction;
                            view.speed_label = p.speed_label();
                            view.eta_label = p.eta_label();
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                view.is_merging = false;
                view.cancel_flag = None;
                match result {
                    Ok(conformed) => {
                        view.progress = 1.0;
                        view.eta_label = None;
                        view.last_output = Some(output_path.clone());
                        view.notice = Some(format!(
                            "Conformance merge complete ({conformed} clip(s) conformed, rest lossless)."
                        ));
                        cx.emit(MergeEvent::Completed {
                            output_path,
                            source_paths,
                            preset_name: "Conformance Merge (Lossless)".to_string(),
                            media_duration_secs,
                            encode_duration_secs: started_at.elapsed().as_secs_f64(),
                        });
                    }
                    Err(MergeError::Conversion(amc_media::ConversionError::Cancelled)) => {
                        view.notice = Some("Conformance merge cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_merge(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.output_stem_input.focus_handle(cx).is_focused(window)
            || self.marker_label_input.focus_handle(cx).is_focused(window)
        {
            return;
        }
        let key_norm = amc_core::normalize_key(event.keystroke.key.as_str());
        let key = key_norm.as_str();
        let mods = event.keystroke.modifiers;
        // The unsaved-edits prompt is modal: Escape cancels it and nothing edits beneath it.
        if self.leave_prompt.is_some() {
            if key == "escape" {
                self.cancel_leave_prompt(cx);
            }
            cx.stop_propagation();
            return;
        }
        if (mods.control || mods.platform) && key.eq_ignore_ascii_case("z") {
            if mods.shift {
                self.redo_edit(cx);
            } else {
                self.undo_edit(cx);
            }
            cx.stop_propagation();
            return;
        }
        if (mods.control || mods.platform) && key.eq_ignore_ascii_case("b") {
            self.split_at_playhead(cx);
            cx.stop_propagation();
            return;
        }
        if (mods.control || mods.platform) && matches!(key, "=" | "+") {
            self.timeline_zoom = (self.timeline_zoom * 1.4).min(12.0);
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if (mods.control || mods.platform) && key == "-" {
            self.timeline_zoom = (self.timeline_zoom / 1.4).max(1.0);
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if mods.alt && !mods.control && !mods.platform && key.eq_ignore_ascii_case("x") {
            self.range_in = None;
            self.range_out = None;
            self.range_drag_anchor = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if mods.control || mods.platform || mods.alt {
            return;
        }
        let frame_step = 1.0 / self.sequence_fps().max(1.0);
        match key {
            "escape" if self.range_in.is_some() || self.range_out.is_some() || self.range_tool_active => {
                self.range_in = None;
                self.range_out = None;
                self.range_drag_anchor = None;
                self.range_tool_active = false;
                cx.notify();
            }
            // Escape leaves the editor (handled by the app) unless group edits are unsaved.
            "escape" if !self.request_leave(LeaveIntent::Back, cx) => {}
            "z" if mods.shift => {
                self.timeline_zoom = 1.0;
                cx.notify();
            }
            "r" => {
                self.range_tool_active = !self.range_tool_active;
                cx.notify();
            }
            "space" | "k" => self.toggle_play(cx),
            "j" => self.shuttle(-1, cx),
            "l" if !mods.shift => self.shuttle(1, cx),
            "l" if mods.shift => {
                self.loop_enabled = !self.loop_enabled;
                cx.notify();
            }
            "b" | "s" => self.split_at_playhead(cx),
            "i" | "q" => self.ripple_trim_at_playhead(true, cx),
            "o" | "w" => self.ripple_trim_at_playhead(false, cx),
            "[" => self.set_range_in(cx),
            "]" => self.set_range_out(cx),
            "delete" | "backspace" => {
                let total = StitchingTimeline::total_duration(&self.clips);
                if normalized_range(self.range_in, self.range_out, total).is_some() {
                    self.delete_selected_range(cx);
                } else if !self.selected_clip_ids.is_empty() || self.selected_clip_id.is_some() {
                    self.delete_selected_clips(cx);
                } else {
                    return;
                }
            }
            "t" => {
                self.timecode_mode = self.timecode_mode.next();
                cx.notify();
            }
            "m" => self.add_or_edit_marker_at_playhead(Some(window), cx),
            "left" => self.step_sequence(if mods.shift { -1.0 } else { -frame_step }, cx),
            "right" => self.step_sequence(if mods.shift { 1.0 } else { frame_step }, cx),
            "up" => self.jump_cut(false, cx),
            "down" => self.jump_cut(true, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn nearest_merge_fps(fps: f64) -> u32 {
    MERGE_FPS_OPTIONS
        .iter()
        .copied()
        .min_by(|a, b| {
            ((*a as f64) - fps)
                .abs()
                .total_cmp(&((*b as f64) - fps).abs())
        })
        .unwrap_or(25)
}

impl Render for MergeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_stream_copy_keyframes(cx);
        self.ensure_stream_meters(cx);
        if let Some(probe) = self.group_lock_probe.clone() {
            let locked = probe(cx);
            if locked && !self.group_locked && self.is_playing {
                self.pause_playback(cx);
            }
            self.group_locked = locked;
        }
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        let theme_border = cx.theme().border;
        let theme_mono = cx.theme().mono_font_family.clone();

        let total_dur = self.total_duration();
        let raw_sum: f64 = StitchingTimeline::total_duration(&self.clips).max(0.01);
        for clip in &self.clips {
            self.clip_wave_paint.entry(clip.id).or_default();
        }
        let wave_paint_caches = self.clip_wave_paint.clone();
        let seq_fps = self.sequence_fps();
        let output_preview = self.preview_output_path(self.mode, cx).display().to_string();
        let can_merge = !self.clips.is_empty() && !self.is_merging;
        let clip_count = self.clips.len();
        let compat = check_stream_copy_compatibility(&self.clips);
        let conformance_ref_idx = self
            .selected_clip_id
            .and_then(|sel| self.clips.iter().position(|c| c.id == sel))
            .unwrap_or(0);
        let conformance = analyze_conformance(&self.clips, conformance_ref_idx);
        let native_mxf = self.mode == MergeMode::StreamCopy
            && self.binaries.bmxtranswrap.is_some()
            && self.clips.len() >= 2
            && self.clips.iter().all(|c| c.is_mxf());

        let active_loc = StitchingTimeline::location_at(&self.clips, self.playhead);
        let active_clip_label = active_loc
            .as_ref()
            .and_then(|loc| {
                self.clips.get(loc.clip_index).map(|c| {
                    format!(
                        "Clip #{} · {} ({})",
                        loc.clip_index + 1,
                        c.file_name(),
                        format_timecode(loc.source_time, seq_fps)
                    )
                })
            })
            .unwrap_or_else(|| "No clip loaded".to_string());

        let playhead_frac = (self.playhead / raw_sum).clamp(0.0, 1.0) as f32;
        let active_range = normalized_range(
            self.range_in,
            self.range_out,
            StitchingTimeline::total_duration(&self.clips),
        );
        let has_partial_range = self.range_in.is_some() || self.range_out.is_some();
        let formatted_playhead = self.timecode_mode.format_position(self.playhead, seq_fps);
        let formatted_total = self
            .timecode_mode
            .format_position(StitchingTimeline::total_duration(&self.clips), seq_fps);
        let output_start_tc = self.clips.first().and_then(|c| {
            let src_tc = c.start_timecode.as_deref()?;
            if !self.ignore_stitch_timecode_trim_offset
                && let Some(start) = c.trim.start
                && start > 0.0005
            {
                amc_core::offset_timecode_by_seconds(src_tc, start, c.fps.unwrap_or(seq_fps))
                    .or_else(|| Some(src_tc.to_string()))
            } else {
                Some(src_tc.to_string())
            }
        });
        // Each clip saved as its own file: the readout is the clip under the playhead, its
        // output timecode (a clip starts at its trimmed in-point's timecode) and its length.
        let per_clip_readout = (!self.merges_clips)
            .then_some(active_loc.as_ref())
            .flatten()
            .and_then(|loc| {
                let clip = self.clips.get(loc.clip_index)?;
                let fps = clip.fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(seq_fps);
                let local = (self.playhead - loc.clip_offset).max(0.0);
                let length = self
                    .timecode_mode
                    .format_position(clip.effective_duration(), fps);
                Some(match clip.start_timecode.as_deref().and_then(|tc| {
                    amc_core::offset_timecode_by_seconds(tc, loc.source_time, fps)
                }) {
                    Some(tc) => format!("Output TC {tc} / {length}"),
                    None => format!(
                        "Relative TC {} / {length}",
                        self.timecode_mode.format_position(local, fps)
                    ),
                })
            });
        let bounds_cell = self.timeline_bounds.clone();
        let bounds_for_click = self.timeline_bounds.clone();
        let can_trim_edges = !self.edits_locked();
        let timeline_min_width = (760.0 * self.timeline_zoom).max(760.0);

        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            // Clip-edge trim drags follow the mouse anywhere on the page.
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.trim_drag.is_none() {
                    return;
                }
                if ev.pressed_button == Some(MouseButton::Left) {
                    this.update_trim_drag(ev.position.x, cx);
                } else {
                    this.finish_trim_drag(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_trim_drag(cx);
                    if this.clip_drop_target.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_trim_drag(cx);
                    if this.clip_drop_target.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            // A clip drag that leaves the timeline drops nowhere.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedTimelineClip>, _, cx| {
                if !this.timeline_bounds.get().contains(&ev.event.position)
                    && this.clip_drop_target.take().is_some()
                {
                    cx.notify();
                }
            }))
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
                                            .child("Timeline & Merge Editor"),
                                    )
                                    .when(clip_count >= 2 && self.merges_clips, |el| {
                                        let (bg, fg, label) = match &compat {
                                            MergeCompatibility::Compatible => (
                                                rgba(0x16a34a33),
                                                rgb(0x86efac),
                                                if native_mxf {
                                                    "✓ Native MXF Stream Copy (bmx)"
                                                } else {
                                                    "✓ Stream Copy Ready"
                                                },
                                            ),
                                            MergeCompatibility::Unknown => (
                                                rgba(0x3f3f4655),
                                                rgb(0xd4d4d8),
                                                "Compatibility Unverified",
                                            ),
                                            MergeCompatibility::Incompatible { .. } => (
                                                rgba(0xd9770633),
                                                rgb(0xfcd34d),
                                                "⚠ Re-encode Recommended",
                                            ),
                                        };
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(px(999.0))
                                                .bg(bg)
                                                .text_xs()
                                                .text_color(fg)
                                                .child(label),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(if self.merges_clips {
                                        format!(
                                            "{clip_count} clip(s)  ·  Timeline: {}  ·  Export: {}",
                                            format_duration(StitchingTimeline::total_duration(&self.clips)),
                                            format_duration(total_dur)
                                        )
                                    } else {
                                        format!(
                                            "{clip_count} clip(s)  ·  Each clip is saved as its own file; the timeline edits each clip's trim."
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(self.editing_group_id, |el, gid| {
                                el.child(
                                    Button::new("merge-save-group")
                                        .primary()
                                        .small()
                                        .disabled(self.is_merging || self.group_locked)
                                        .label("✓ Save to Group")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.editing_group_id == Some(gid) {
                                                this.emit_group_save(cx);
                                            }
                                        })),
                                )
                            })
                            .child(
                                Button::new("merge-import-card")
                                    .outline()
                                    .small()
                                    .disabled(self.is_merging)
                                    .label("Import Card…")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(MergeEvent::RequestOpenCameraCard);
                                    })),
                            )
                            .child(
                                Button::new("merge-load-queue")
                                    .outline()
                                    .small()
                                    .disabled(self.is_merging)
                                    .label("Sync from Queue")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.request_leave(LeaveIntent::SyncFromQueue, cx) {
                                            cx.emit(MergeEvent::RequestSyncFromQueue);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("merge-add-disk")
                                    .outline()
                                    .small()
                                    .disabled(self.is_merging || self.edits_locked())
                                    .label("+ Add Clips…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_clips_from_disk(cx);
                                    })),
                            )
                            .when(!self.clips.is_empty() && !self.is_merging, |el| {
                                el.child(
                                    Button::new("merge-clear")
                                        .ghost()
                                        .small()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pause_playback(cx);
                                            this.history
                                                .push_snapshot_with_markers(&this.clips, &this.markers);
                                            this.clips.clear();
                                            this.editing_group_id = None;
                                            this.selected_clip_id = None;
                                            this.markers.clear();
                                            this.current_frame = None;
                                            this.loaded_clip_index = None;
                                            this.loaded_clip_path = None;
                                            this.playhead = 0.0;
                                            this.last_output = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("merge-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pause_playback(cx);
                                        if this.request_leave(LeaveIntent::Back, cx) {
                                            cx.emit(MergeEvent::Close);
                                        }
                                    })),
                            ),
                    ),
            )
            // Compatibility warning banner when user selects StreamCopy on incompatible clips
            .when_some(
                match (&compat, self.mode) {
                    (MergeCompatibility::Incompatible { reasons }, MergeMode::StreamCopy)
                        if clip_count >= 2 && self.merges_clips =>
                    {
                        Some(reasons.join(" · "))
                    }
                    _ => None,
                },
                |el, reason_text| {
                    el.child(
                        div()
                            .w_full()
                            .px_5()
                            .py_2()
                            .bg(design::banner::WARNING.bg)
                            .border_b(design::HAIRLINE)
                            .border_color(design::banner::WARNING.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xfcd34d))
                                    .truncate()
                                    .child(format!(
                                        "Stream Copy mismatch: {reason_text}. Switch to Re-encode for a clean stitch."
                                    )),
                            )
                            .child(
                                Button::new("merge-switch-reencode")
                                    .outline()
                                    .xsmall()
                                    .label("Switch to Re-encode")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mode = MergeMode::Reencode;
                                        cx.notify();
                                    })),
                            ),
                    )
                },
            )
            // Read-only banner while the opened group encodes (Swift disables the editor)
            .when(self.edits_locked(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(rgb(0xfcd34d))
                        .child("This group is encoding. The timeline is read-only until it finishes."),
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
                        .text_color(rgb(0xfde047))
                        .child(msg),
                )
            })
            // Completed banner with Drag-Out, Copy Path, Open Folder, Add to Queue
            .when_some(self.last_output.clone(), |el, out_path| {
                let path_for_btn = out_path.clone();
                let path_for_copy = out_path.clone();
                let path_for_reveal = out_path.clone();
                let out_name = out_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("merged")
                    .to_string();
                let preview_thumb = self.current_frame.clone();
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::SUCCESS.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::SUCCESS.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x86efac))
                                .truncate()
                                .child(format!("Merged successfully → {}", out_path.display())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(render_draggable_file_chip(
                                    "merge-drag-output",
                                    out_path,
                                    out_name,
                                    preview_thumb,
                                ))
                                .child(
                                    Button::new("merge-copy-output")
                                        .ghost()
                                        .xsmall()
                                        .label("Copy Path")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let s = path_for_copy.display().to_string();
                                            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                                            this.notice = Some(format!("Copied path: {s}"));
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("merge-reveal-output")
                                        .outline()
                                        .xsmall()
                                        .label("Open Folder")
                                        .on_click(move |_, _, _| {
                                            crate::reveal_path_on_disk(&path_for_reveal);
                                        }),
                                )
                                .child(
                                    Button::new("merge-enqueue-result")
                                        .outline()
                                        .xsmall()
                                        .label("Add to Queue")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(MergeEvent::EnqueueOutput(path_for_btn.clone()));
                                        })),
                                ),
                        ),
                )
            })
            // ── SCROLLABLE WORKSPACE ──────────────────────────────────────────
            .child(
                div()
                    .id("merge-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // ── LIVE SEQUENCE PREVIEW + TRANSPORT ──────────────────────
                    .child(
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
                                // Video canvas (16:9 centered)
                                div()
                                    .w_full()
                                    .h(px(260.0))
                                    .rounded(px(8.0))
                                    .bg(design::surface::WELL)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .shadow(design::shadow::well_inset())
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .relative()
                                    .when_some(self.current_frame.clone(), |el, frame| {
                                        el.child(
                                            img(frame)
                                                .size_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    })
                                    .when(self.current_frame.is_none(), |el| {
                                        let msg = if let Some(err) = &self.player_error {
                                            format!("Preview unavailable ({err})")
                                        } else if self.clips.is_empty() {
                                            "Load clips from a Camera Card, Queue, or Disk to start editing".to_string()
                                        } else {
                                            "Loading clip preview…".to_string()
                                        };
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child(msg),
                                        )
                                    })
                                    // Top-left active clip overlay pill
                                    .when(!self.clips.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top_2()
                                                .left_2()
                                                .px_2()
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .bg(rgba(0x000000aa))
                                                .text_xs()
                                                .text_color(rgb(0xe5e7eb))
                                                .child(active_clip_label.clone()),
                                        )
                                    })
                                    // Top-right sequence output timecode pill (click or press T to cycle)
                                    .when(!self.clips.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .id("tl-output-tc")
                                                .absolute()
                                                .top_2()
                                                .right_2()
                                                .px_2()
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .bg(rgba(0x000000aa))
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::DEFAULT)
                                                .hover(|s| s.border_color(design::ring::STRONG))
                                                .cursor_pointer()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0x93c5fd))
                                                .tooltip(design::tooltip(if self.merges_clips {
                                                    "Click or press T to cycle Timecode / Elapsed / Frames"
                                                } else {
                                                    "Each clip is saved as its own file. The time is the selected clip’s output timecode, and the value after / is that clip’s length."
                                                }))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.timecode_mode = this.timecode_mode.next();
                                                    cx.notify();
                                                }))
                                                .child({
                                                    let readout = if let Some(readout) = per_clip_readout.clone() {
                                                        readout
                                                    } else if let Some(ref otc) = output_start_tc {
                                                        format!(
                                                            "{formatted_playhead} / {formatted_total}  ·  Out TC {otc}"
                                                        )
                                                    } else {
                                                        format!(
                                                            "{formatted_playhead} / {formatted_total}"
                                                        )
                                                    };
                                                    // Shuttle speed while playing, like Swift's rate readout.
                                                    if self.is_playing {
                                                        format!("{readout}  ·  {}", shuttle_rate_label(self.shuttle_speed))
                                                    } else {
                                                        readout
                                                    }
                                                }),
                                        )
                                    }),
                            )
                            // Transport + Non-destructive Edit Toolbar
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        // Playback controls
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new("tl-prev-cut")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("⏮ Cut")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.jump_cut(false, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-step-back")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("-1f")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let step = -1.0 / this.sequence_fps().max(1.0);
                                                        this.step_sequence(step, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-play-toggle")
                                                    .primary()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label(if self.is_playing {
                                                        "⏸ Pause"
                                                    } else {
                                                        "▶ Play"
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_play(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-step-fwd")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("+1f")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let step = 1.0 / this.sequence_fps().max(1.0);
                                                        this.step_sequence(step, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-next-cut")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("Cut ⏭")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.jump_cut(true, cx);
                                                    })),
                                            )
                                            .child({
                                                let btn = Button::new("tl-loop")
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label(if self.loop_enabled {
                                                        "Loop: On"
                                                    } else {
                                                        "Loop"
                                                    });
                                                let btn = if self.loop_enabled {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.loop_enabled = !this.loop_enabled;
                                                    cx.notify();
                                                }))
                                            }),
                                    )
                                    .child(
                                        // Non-destructive edit tools
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                Button::new("tl-split")
                                                    .outline()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("✂ Split (B)")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.split_at_playhead(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-trim-in")
                                                    .outline()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("⇤ Trim In (I)")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.ripple_trim_at_playhead(true, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-trim-out")
                                                    .outline()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("⇥ Trim Out (O)")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.ripple_trim_at_playhead(false, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-reset-trim")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.selected_clip_id.is_none())
                                                    .label("Reset Trim")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.reset_selected_trim(cx);
                                                    })),
                                            )
                                            .when(self.clips.len() > 1, |row| {
                                                row.child(
                                                    Button::new("tl-reset-all-trims")
                                                        .ghost()
                                                        .xsmall()
                                                        .label(if self.selected_clip_ids.len() > 1 {
                                                            format!("Reset Trims ({})", self.selected_clip_ids.len())
                                                        } else {
                                                            "Reset All Trims".into()
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.reset_all_trims(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tl-sort-az")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Sort A→Z")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sort_clips(0, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tl-sort-za")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Z→A")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sort_clips(1, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tl-sort-dur")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Dur")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sort_clips(2, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tl-sort-date-asc")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Old→New")
                                                        .tooltip("Sort clips by file creation/modified date (oldest first)")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sort_clips(3, cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tl-sort-date-desc")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("New→Old")
                                                        .tooltip("Sort clips by file creation/modified date (newest first)")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sort_clips(4, cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("tl-range-in")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("[ Range In")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_range_in(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-range-out")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(self.clips.is_empty())
                                                    .label("Range Out ]")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_range_out(cx);
                                                    })),
                                            )
                                            .when_some(active_range, |el, (r_start, r_end)| {
                                                el.child(
                                                    Button::new("tl-delete-range")
                                                        .danger()
                                                        .xsmall()
                                                        .label(format!(
                                                            "✂ Delete Range ({})",
                                                            format_duration(r_end - r_start)
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.delete_selected_range(cx);
                                                        })),
                                                )
                                            })
                                            .when(has_partial_range, |el| {
                                                el.child(
                                                    Button::new("tl-clear-range")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Clear Range")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.clear_range(cx);
                                                        })),
                                                )
                                            })
                                            .when(self.merges_clips, |el| {
                                                el.child(
                                                    Button::new("tl-marker")
                                                        .ghost()
                                                        .xsmall()
                                                        .disabled(self.clips.is_empty())
                                                        .label("⚑ Marker (M)")
                                                        .tooltip("Add a marker at the playhead (M). Click a timeline marker to edit its note.")
                                                        .on_click(cx.listener(|this, _, window, cx| {
                                                            this.add_or_edit_marker_at_playhead(
                                                                Some(window),
                                                                cx,
                                                            );
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("tl-undo")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(!self.history.can_undo())
                                                    .label("↶ Undo")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.undo_edit(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("tl-redo")
                                                    .ghost()
                                                    .xsmall()
                                                    .disabled(!self.history.can_redo())
                                                    .label("↷ Redo")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.redo_edit(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            // Interactive Scrubbable Visual Timeline Track
                            .child(
                                div()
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
                                                    .child("TIMELINE  (Click to scrub · Drag to reorder · Drag edges to trim · Space/B/I/O/[/]/Del/M)")
                                                    .when(self.is_stream_copy() && !self.clips.is_empty(), |el| {
                                                        el.child(
                                                            div()
                                                                .font_weight(FontWeight::NORMAL)
                                                                .child(if self.keyframe_scan_in_flight.is_some() {
                                                                    "Finding keyframes…"
                                                                } else {
                                                                    "Stream Copy trims snap to keyframes"
                                                                }),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("tl-snap-kf")
                                                            .ghost()
                                                            .xsmall()
                                                            .disabled(self.clips.is_empty())
                                                            .label("Snap KF")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.snap_playhead_to_keyframe(cx);
                                                            })),
                                                    )
                                                    .when(self.export_stitch_markers && self.merges_clips, |el| {
                                                        el.child(
                                                            div()
                                                                .px_1p5()
                                                                .py(px(1.0))
                                                                .rounded(design::radius::XS)
                                                                .bg(design::chip::GREEN.bg)
                                                                .border(design::HAIRLINE)
                                                                .border_color(design::chip::GREEN.border)
                                                                .text_xs()
                                                                .text_color(design::chip::GREEN.fg)
                                                                .child("Auto EDL+Chapters"),
                                                        )
                                                        .child(
                                                            Button::new("tl-existing-chapters")
                                                                .ghost()
                                                                .xsmall()
                                                                .label(if self.replace_existing_chapters {
                                                                    "Existing chapters: Replace"
                                                                } else {
                                                                    "Existing chapters: Keep"
                                                                })
                                                                .tooltip("When clips already contain chapters: keep them in the merged file, or replace them with chapters at each clip boundary. Timeline markers are added either way, and the EDL lists cuts and markers.")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.replace_existing_chapters = !this.replace_existing_chapters;
                                                                    cx.emit(MergeEvent::ReplaceExistingChaptersChanged(
                                                                        this.replace_existing_chapters,
                                                                    ));
                                                                    cx.notify();
                                                                })),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new("tl-visual-style")
                                                            .ghost()
                                                            .xsmall()
                                                            .label(self.track_visuals.label())
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.track_visuals =
                                                                    this.track_visuals.next();
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .when(!self.clips.is_empty() || !self.markers.is_empty(), |el| {
                                                        el.child(
                                                            Button::new("tl-exp-drp")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("DRP")
                                                                .tooltip("Export DaVinci Resolve Project (.drp) with clips, trims, transitions & markers")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_nle_project(
                                                                        amc_nle::NleExportFormat::DaVinciResolveDrp,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("tl-exp-prproj")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("PRPROJ")
                                                                .tooltip("Export Adobe Premiere Pro Project (.prproj) with clips, trims, transitions & markers")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_nle_project(
                                                                        amc_nle::NleExportFormat::PremiereProPrproj,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("tl-exp-fcpxml")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("FCPXML")
                                                                .tooltip("Export Final Cut Pro XML (.fcpxml) with clips, trims, transitions & markers")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_nle_project(
                                                                        amc_nle::NleExportFormat::FinalCutProXml,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("tl-exp-edl")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("EDL")
                                                                .tooltip("Export CMX 3600 EDL (.edl)")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_markers(
                                                                        amc_core::MarkerExportFormat::Cmx3600Edl,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("tl-exp-csv")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("CSV")
                                                                .tooltip("Export DaVinci Resolve Marker CSV (.csv)")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_markers(
                                                                        amc_core::MarkerExportFormat::ResolveCsv,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                        .child(
                                                            Button::new("tl-exp-ffmeta")
                                                                .ghost()
                                                                .xsmall()
                                                                .label("Chapters")
                                                                .tooltip("Export FFmpeg Chapters metadata (.ffmeta)")
                                                                .on_click(cx.listener(|this, _, _, cx| {
                                                                    this.export_markers(
                                                                        amc_core::MarkerExportFormat::FfmpegChapters,
                                                                        cx,
                                                                    );
                                                                })),
                                                        )
                                                    })
                                                    .child({
                                                        let b = Button::new("tl-range-tool")
                                                            .xsmall()
                                                            .label("Range [R]")
                                                            .tooltip("Toggle Range Selection Tool (or Cmd/Ctrl+Drag across timeline; Alt+X clears)");
                                                        let b = if self.range_tool_active {
                                                            b.primary()
                                                        } else {
                                                            b.ghost()
                                                        };
                                                        b.on_click(cx.listener(|this, _, _, cx| {
                                                            this.range_tool_active = !this.range_tool_active;
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .child(
                                                        Button::new("tl-wave-scale")
                                                            .ghost()
                                                            .xsmall()
                                                            .label(format!(
                                                                "Wave {}×",
                                                                self.waveform_gain_scale as u32
                                                            ))
                                                            .tooltip("Amplify timeline waveform visual height (1×–16×, does not affect audio gain)")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.cycle_waveform_gain_scale(cx);
                                                            })),
                                                    )
                                                    .child({
                                                        let b = Button::new("tl-vu-toggle")
                                                            .xsmall()
                                                            .label("VU")
                                                            .tooltip("Toggle live source stereo dBFS audio meter");
                                                        let b = if self.show_audio_meter {
                                                            b.primary()
                                                        } else {
                                                            b.ghost()
                                                        };
                                                        b.on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_audio_meter = !this.show_audio_meter;
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .child({
                                                        let b = Button::new("tl-cut-info")
                                                            .xsmall()
                                                            .label("ⓘ")
                                                            .tooltip("Show Stream Copy keyframe cut-accuracy details for active clip");
                                                        let b = if self.show_cut_info {
                                                            b.primary()
                                                        } else {
                                                            b.ghost()
                                                        };
                                                        b.on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_cut_info = !this.show_cut_info;
                                                            cx.notify();
                                                        }))
                                                    })
                                                    .child(
                                                        Button::new("tl-zoom-out")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("−")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.timeline_zoom = (this.timeline_zoom / 1.5).max(1.0);
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("tl-zoom-fit")
                                                            .ghost()
                                                            .xsmall()
                                                            .label(format!("Fit ({:.1}x)", self.timeline_zoom))
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.timeline_zoom = 1.0;
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("tl-zoom-in")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("+")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.timeline_zoom = (this.timeline_zoom * 1.5).min(32.0);
                                                                cx.notify();
                                                            })),
                                                    ),
                                            ),
                                    )
                                    // Live Source Audio Meter panel (Swift SourceAudioMeterPanel parity)
                                    .when(self.show_audio_meter, |el| {
                                        let active_loc = StitchingTimeline::location_at(&self.clips, self.playhead);
                                        // Several streams or more than two channels: per-stream meter.
                                        let stream_meter = active_loc.as_ref().and_then(|loc| {
                                            let clip = self.clips.get(loc.clip_index)?;
                                            self.render_stream_meter(
                                                &clip.path,
                                                loc.source_time,
                                                theme_mono.clone(),
                                                theme_border,
                                                theme_muted,
                                                cx,
                                            )
                                        });
                                        if let Some(meter) = stream_meter {
                                            return el.child(meter);
                                        }
                                        let sample = active_loc
                                            .and_then(|loc| {
                                                let clip = self.clips.get(loc.clip_index)?;
                                                let meter = self.clip_audio_meters.get(&clip.path)?;
                                                meter.sample_at(loc.source_time)
                                            })
                                            .unwrap_or_default();
                                        let hold_l = if self.is_playing {
                                            sample.left_peak_db.max(self.peak_hold_l_db)
                                        } else {
                                            sample.left_peak_db
                                        };
                                        let hold_r = if self.is_playing {
                                            sample.right_peak_db.max(self.peak_hold_r_db)
                                        } else {
                                            sample.right_peak_db
                                        };
                                        el.child(render_stereo_audio_meter(
                                            sample,
                                            hold_l,
                                            hold_r,
                                            theme_mono.clone(),
                                            theme_border,
                                            theme_muted,
                                        ))
                                    })
                                    // Stream Copy Keyframe Cut-Accuracy Info panel (Swift TimelineInfoPopover parity)
                                    .when(self.show_cut_info, |el| {
                                        let active_clip = self
                                            .selected_clip_id
                                            .and_then(|id| self.clips.iter().find(|c| c.id == id))
                                            .or_else(|| self.clips.first());
                                        let info_text = if let Some(clip) = active_clip {
                                            let req_start = clip.trim.start.unwrap_or(0.0);
                                            let req_end = clip.trim.end.or(clip.source_duration).unwrap_or(0.0);
                                            let kf_detail = if let Some(kf) = self.clip_keyframes.get(&clip.path) {
                                                let seek_kf = kf.floor_at_or_before(req_start).unwrap_or(0.0);
                                                let delta = (req_start - seek_kf).max(0.0);
                                                format!(
                                                    "Nearest KF seek: {} (Δ {:.2}s earlier) · {} keyframes",
                                                    format_timecode(seek_kf, clip.fps.unwrap_or(seq_fps)),
                                                    delta,
                                                    kf.len()
                                                )
                                            } else {
                                                "Keyframes not scanned yet (click Scan KF)".to_string()
                                            };
                                            format!(
                                                "{}  •  Start: {}  •  End: {}  •  {kf_detail}",
                                                clip.file_name(),
                                                format_timecode(req_start, clip.fps.unwrap_or(seq_fps)),
                                                format_timecode(req_end, clip.fps.unwrap_or(seq_fps)),
                                            )
                                        } else {
                                            "Add clips to inspect Stream Copy keyframe cut accuracy.".to_string()
                                        };
                                        el.child(
                                            div()
                                                .w_full()
                                                .px_3()
                                                .py_1p5()
                                                .rounded(design::radius::MD)
                                                .bg(design::banner::INFO.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::banner::INFO.border)
                                                .text_xs()
                                                .font_family(theme_mono.clone())
                                                .text_color(design::banner::INFO.fg)
                                                .child(info_text),
                                        )
                                    })
                                    // Horizontally scrollable timeline viewport
                                    .child(
                                        div()
                                            .id("tl-track-scroll")
                                            .w_full()
                                            .overflow_x_scroll()
                                            .rounded(px(8.0))
                                            .bg(design::surface::WELL)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .shadow(design::shadow::well_inset())
                                            .flex()
                                            .flex_col()
                                            .when(!self.clips.is_empty(), |el| {
                                                el.child(self.render_timeline_ruler(
                                                    raw_sum,
                                                    seq_fps,
                                                    timeline_min_width,
                                                    output_start_tc.as_deref(),
                                                    cx,
                                                ))
                                            })
                                            .child({
                                                let bounds_for_move = bounds_for_click.clone();
                                                div()
                                                    .id("tl-track-surface")
                                                    .w(if self.timeline_zoom > 1.01 {
                                                        px(timeline_min_width).into()
                                                    } else {
                                                        Length::Definite(relative(1.0))
                                                    })
                                                    .h(px(62.0))
                                                    .p_1()
                                                    .relative()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(2.0))
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                                            this.focus_handle.focus(window, cx);
                                                            let bounds = bounds_for_click.get();
                                                            let width = f32::from(bounds.size.width).max(1.0);
                                                            let rel_x = f32::from(ev.position.x - bounds.origin.x);
                                                            let frac = (rel_x / width).clamp(0.0, 1.0) as f64;
                                                            let total = StitchingTimeline::total_duration(&this.clips);
                                                            let t = frac * total;
                                                            if this.range_tool_active || ev.modifiers.control || ev.modifiers.platform {
                                                                let t = this.snap_range_time(t);
                                                                this.range_drag_anchor = Some(t);
                                                                this.range_in = Some(t);
                                                                this.range_out = Some(t);
                                                                cx.notify();
                                                            } else {
                                                                this.scrub_dragging = true;
                                                                this.seek_sequence(t, this.is_playing, cx);
                                                            }
                                                        }),
                                                    )
                                                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                                        if ev.pressed_button != Some(MouseButton::Left) {
                                                            let changed = this.range_drag_anchor.take().is_some()
                                                                || std::mem::take(&mut this.scrub_dragging);
                                                            if changed {
                                                                cx.notify();
                                                            }
                                                            return;
                                                        }
                                                        if let Some(anchor) = this.range_drag_anchor {
                                                            let bounds = bounds_for_move.get();
                                                            let width = f32::from(bounds.size.width).max(1.0);
                                                            let rel_x = f32::from(ev.position.x - bounds.origin.x);
                                                            let frac = (rel_x / width).clamp(0.0, 1.0) as f64;
                                                            let total = StitchingTimeline::total_duration(&this.clips);
                                                            let cur = this.snap_range_time(frac * total);
                                                            this.range_in = Some(anchor.min(cur));
                                                            this.range_out = Some(anchor.max(cur));
                                                            cx.notify();
                                                        } else if this.scrub_dragging {
                                                            let bounds = bounds_for_move.get();
                                                            let width = f32::from(bounds.size.width).max(1.0);
                                                            let rel_x = f32::from(ev.position.x - bounds.origin.x);
                                                            let frac = (rel_x / width).clamp(0.0, 1.0) as f64;
                                                            let total = StitchingTimeline::total_duration(&this.clips);
                                                            this.seek_sequence(frac * total, false, cx);
                                                        }
                                                    }))
                                                    .on_mouse_up(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            let changed = this.range_drag_anchor.take().is_some()
                                                                || std::mem::take(&mut this.scrub_dragging);
                                                            if changed {
                                                                cx.notify();
                                                            }
                                                        }),
                                                    )
                                                    .on_mouse_up_out(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            let changed = this.range_drag_anchor.take().is_some()
                                                                || std::mem::take(&mut this.scrub_dragging);
                                                            if changed {
                                                                cx.notify();
                                                            }
                                                        }),
                                                    )
                                                    // Drops between clips use the last gap the drag showed.
                                                    .on_drop(cx.listener(|this, drag: &DraggedTimelineClip, _, cx| {
                                                        if let Some((boundary, _, _)) = this.clip_drop_target {
                                                            this.move_clips_to(&drag.ids, boundary, cx);
                                                        }
                                                    }))
                                                    // Bounds observer canvas
                                                    .child(
                                                        canvas(
                                                            move |bounds, _, _| {
                                                                bounds_cell.set(bounds);
                                                            },
                                                            |_, _, _, _| {},
                                                        )
                                                        .absolute()
                                                        .inset_0(),
                                                    )
                                                    // "Move N clips here" insertion marker (Swift insertionBoundary overlay)
                                                    .when_some(self.clip_drop_target, |el, (_, x, count)| {
                                                        let origin = self.timeline_bounds.get();
                                                        let rel = f32::from(x - origin.origin.x);
                                                        let width = f32::from(origin.size.width);
                                                        el.child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .bottom_0()
                                                                .left(px(rel - 1.5))
                                                                .w(px(3.0))
                                                                .bg(rgb(0xfde047)),
                                                        )
                                                        .child(
                                                            div()
                                                                .absolute()
                                                                .top(px(2.0))
                                                                .left(px((rel - 60.0).min(width - 130.0).max(0.0)))
                                                                .px_1p5()
                                                                .rounded(design::radius::XS)
                                                                .bg(design::surface::POPOVER)
                                                                .border(design::HAIRLINE)
                                                                .border_color(rgb(0xfde047))
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(rgb(0xffffff))
                                                                .child(if count == 1 {
                                                                    "Move clip here".to_string()
                                                                } else {
                                                                    format!("Move {count} clips here")
                                                                }),
                                                        )
                                                    })
                                                    .when(self.clips.is_empty(), |el| {
                                                        el.justify_center().child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(theme_muted)
                                                                .child("Import a Camera Card, Sync from Queue, or add clips to build a timeline"),
                                                        )
                                                    })
                                                    // Clip blocks (draggable to reorder, with optional filmstrip & waveform layers)
                                                    .children(self.clips.iter().enumerate().map(|(idx, clip)| {
                                                        let frac = (clip.effective_duration() / raw_sum)
                                                            .clamp(0.03, 1.0)
                                                            as f32;
                                                        let color =
                                                            SEGMENT_COLORS[idx % SEGMENT_COLORS.len()];
                                                        let is_sel = self.selected_clip_id == Some(clip.id);
                                                        let has_trim = clip.trim.start.is_some()
                                                            || clip.trim.end.is_some();
                                                        let show_strip = matches!(
                                                            self.track_visuals,
                                                            TrackVisualStyle::StripAndWave
                                                                | TrackVisualStyle::Strip
                                                        );
                                                        let show_wave = matches!(
                                                            self.track_visuals,
                                                            TrackVisualStyle::StripAndWave
                                                                | TrackVisualStyle::Wave
                                                        );
                                                        let strip_img = show_strip
                                                            .then(|| self.clip_filmstrips.get(&clip.path).cloned())
                                                            .flatten();
                                                        // Swift `StitchingClipWaveform`: the trimmed part of the
                                                        // source, drawn at the block's pixel density.
                                                        let wave_img = show_wave
                                                            .then(|| self.clip_waveforms.get(&clip.path).cloned())
                                                            .flatten()
                                                            .map(|envelopes| {
                                                                let input = WaveformPaintInput {
                                                                    envelopes,
                                                                    source_start: clip.trim.start.unwrap_or(0.0),
                                                                    duration: clip.effective_duration(),
                                                                    gain: f64::from(self.waveform_gain_scale),
                                                                    scale: WaveformAmplitudeScale::Linear,
                                                                    marks_clipping: false,
                                                                };
                                                                let cache = wave_paint_caches
                                                                    .get(&clip.id)
                                                                    .cloned()
                                                                    .unwrap_or_default();
                                                                (input, cache)
                                                            });
                                                        let has_visual_bg = strip_img.is_some() || wave_img.is_some();
                                                        // Dragging a clip of a multi-selection moves the whole selection.
                                                        let drag_payload = if self.selected_clip_ids.len() > 1
                                                            && self.selected_clip_ids.contains(&clip.id)
                                                        {
                                                            let ids: Vec<QueueItemId> = self
                                                                .clips
                                                                .iter()
                                                                .filter(|c| self.selected_clip_ids.contains(&c.id))
                                                                .map(|c| c.id)
                                                                .collect();
                                                            DraggedTimelineClip {
                                                                label: format!("{} clips", ids.len()),
                                                                ids,
                                                            }
                                                        } else {
                                                            DraggedTimelineClip {
                                                                ids: vec![clip.id],
                                                                label: format!("#{} {}", idx + 1, clip.file_name()),
                                                            }
                                                        };
                                                        let clip_id_click = clip.id;
                                                        let is_multi_sel =
                                                            self.selected_clip_ids.contains(&clip.id);
                                                        let clip_fps =
                                                            clip.fps.unwrap_or(seq_fps).max(1.0);
                                                        let trim_in_frames = clip
                                                            .trim
                                                            .start
                                                            .filter(|&s| s > 0.01)
                                                            .map(|s| (s * clip_fps).round() as u64);
                                                        let trim_out_frames = clip
                                                            .trim
                                                            .end
                                                            .zip(clip.source_duration)
                                                            .and_then(|(e, total_s)| {
                                                                let rem = total_s - e;
                                                                (rem > 0.01).then(|| {
                                                                    (rem * clip_fps).round() as u64
                                                                })
                                                            });
                                                        div()
                                                            .id(SharedString::from(format!("tl-clip-{}", clip.id)))
                                                            .relative()
                                                            .h_full()
                                                            .w(relative(frac))
                                                            .min_w(px(36.0))
                                                            .rounded(px(5.0))
                                                            .bg(rgba(color))
                                                            .border_2()
                                                            .border_color(if is_sel || is_multi_sel {
                                                                rgb(0xffffff)
                                                            } else {
                                                                rgb(0x111216)
                                                            })
                                                            .overflow_hidden()
                                                            .flex()
                                                            .flex_col()
                                                            .justify_center()
                                                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                                                if ev.modifiers().control || ev.modifiers().platform {
                                                                    if !this.selected_clip_ids.remove(&clip_id_click) {
                                                                        this.selected_clip_ids.insert(clip_id_click);
                                                                    }
                                                                    this.selected_clip_id = Some(clip_id_click);
                                                                    cx.notify();
                                                                } else if ev.modifiers().shift {
                                                                    if let Some(anchor_id) = this.selected_clip_id
                                                                        && let Some(a) = this.clips.iter().position(|c| c.id == anchor_id)
                                                                        && let Some(b) = this.clips.iter().position(|c| c.id == clip_id_click)
                                                                    {
                                                                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                                                                        for c in &this.clips[lo..=hi] {
                                                                            this.selected_clip_ids.insert(c.id);
                                                                        }
                                                                    }
                                                                    this.selected_clip_id = Some(clip_id_click);
                                                                    cx.notify();
                                                                } else {
                                                                    this.selected_clip_ids.clear();
                                                                    this.selected_clip_id = Some(clip_id_click);
                                                                    cx.notify();
                                                                }
                                                            }))
                                                            .on_drag(drag_payload, |d, _, _, cx| {
                                                                let label = d.label.clone();
                                                                cx.new(|_| TimelineClipGhost { label })
                                                            })
                                                            .drag_over::<DraggedTimelineClip>(|s, _, _, _| {
                                                                s.border_color(rgb(0xfde047))
                                                            })
                                                            .on_drag_move(cx.listener(
                                                                move |this, ev: &DragMoveEvent<DraggedTimelineClip>, _, cx| {
                                                                    let (b, pos) = (ev.bounds, ev.event.position);
                                                                    if !b.contains(&pos) {
                                                                        return;
                                                                    }
                                                                    // The nearer edge of the hovered clip is the gap.
                                                                    let after = pos.x > b.center().x;
                                                                    let target = (
                                                                        if after { idx + 1 } else { idx },
                                                                        if after { b.right() } else { b.left() },
                                                                        ev.drag(cx).ids.len(),
                                                                    );
                                                                    if this.clip_drop_target != Some(target) {
                                                                        this.clip_drop_target = Some(target);
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                            .on_drop(cx.listener(move |this, drag: &DraggedTimelineClip, _, cx| {
                                                                let boundary = this
                                                                    .clip_drop_target
                                                                    .map(|(b, _, _)| b)
                                                                    .unwrap_or(idx);
                                                                this.move_clips_to(&drag.ids, boundary, cx);
                                                            }))
                                                            .when_some(strip_img, |el, strip| {
                                                                el.child(
                                                                    div()
                                                                        .absolute()
                                                                        .inset_0()
                                                                        .opacity(0.62)
                                                                        .child(
                                                                            img(strip)
                                                                                .size_full()
                                                                                .object_fit(ObjectFit::Cover),
                                                                        ),
                                                                )
                                                            })
                                                            .when_some(wave_img, |el, (input, cache)| {
                                                                el.child(
                                                                    div()
                                                                        .absolute()
                                                                        .inset_0()
                                                                        .opacity(if show_strip { 0.55 } else { 0.85 })
                                                                        .child(
                                                                            canvas(
                                                                                |_, _, _| {},
                                                                                move |bounds, _, window, _| {
                                                                                    paint_waveform(&input, &cache, bounds, window);
                                                                                },
                                                                            )
                                                                            .size_full(),
                                                                        ),
                                                                )
                                                            })
                                                            .when_some(
                                                                self.clip_keyframes.get(&clip.path).cloned(),
                                                                |el, kf_idx| {
                                                                    let trim_in = clip.trim.start.unwrap_or(0.0);
                                                                    let eff = clip.effective_duration().max(0.01);
                                                                    let trim_out = trim_in + eff;
                                                                    let in_range: Vec<f32> = kf_idx
                                                                        .timestamps
                                                                        .iter()
                                                                        .copied()
                                                                        .filter(|&t| t >= trim_in && t <= trim_out)
                                                                        .map(|t| ((t - trim_in) / eff).clamp(0.0, 1.0) as f32)
                                                                        .collect();
                                                                    let stride = (in_range.len() / 64).max(1);
                                                                    el.children(
                                                                        in_range
                                                                            .into_iter()
                                                                            .step_by(stride)
                                                                            .map(|f| {
                                                                                div()
                                                                                    .absolute()
                                                                                    .top_0()
                                                                                    .left(relative(f))
                                                                                    .w(px(1.5))
                                                                                    .h(px(6.0))
                                                                                    .bg(rgba(0xfbbf24dd))
                                                                            }),
                                                                    )
                                                                },
                                                            )
                                                            .when(has_visual_bg, |el| {
                                                                el.child(
                                                                    div()
                                                                        .absolute()
                                                                        .inset_0()
                                                                        .bg(rgba(0x09090b66)),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .relative()
                                                                    .px_2()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .font_weight(FontWeight::SEMIBOLD)
                                                                            .text_color(rgb(0xffffff))
                                                                            .truncate()
                                                                            .child(format!(
                                                                                "#{} {}{}",
                                                                                idx + 1,
                                                                                if has_trim { "✂ " } else { "" },
                                                                                clip.file_name()
                                                                            )),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(rgba(0xffffffcc))
                                                                            .truncate()
                                                                            .child({
                                                                                let base = format_duration(clip.effective_duration());
                                                                                match (trim_in_frames, trim_out_frames) {
                                                                                    (Some(li), Some(ro)) => format!("-{li}f · {base} · -{ro}f"),
                                                                                    (Some(li), None) => format!("-{li}f · {base}"),
                                                                                    (None, Some(ro)) => format!("{base} · -{ro}f"),
                                                                                    (None, None) => base,
                                                                                }
                                                                            }),
                                                                    ),
                                                            )
                                                            .when(can_trim_edges, |el| {
                                                                let dragging = self
                                                                    .trim_drag
                                                                    .as_ref()
                                                                    .filter(|d| d.clip_id == clip.id)
                                                                    .map(|d| d.start);
                                                                el.child(Self::trim_handle(
                                                                    clip.id,
                                                                    true,
                                                                    dragging == Some(true),
                                                                    cx,
                                                                ))
                                                                .child(Self::trim_handle(
                                                                    clip.id,
                                                                    false,
                                                                    dragging == Some(false),
                                                                    cx,
                                                                ))
                                                            })
                                                    }))
                                                    // Selected Range Overlay ([ .. ]) for Range Deletion / Loop
                                                    .when_some(active_range, |el, (r_start, r_end)| {
                                                        let rf0 = (r_start / raw_sum).clamp(0.0, 1.0) as f32;
                                                        let rf1 = (r_end / raw_sum).clamp(rf0 as f64, 1.0) as f32;
                                                        el.child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .bottom_0()
                                                                .left(relative(rf0))
                                                                .w(relative((rf1 - rf0).max(0.006)))
                                                                .bg(rgba(0xef444444))
                                                                .border_2()
                                                                .border_color(rgb(0xf87171)),
                                                        )
                                                    })
                                                    // Single-edge Range In marker before Range Out is set
                                                    .when(active_range.is_none(), |el| {
                                                        el.when_some(self.range_in, |el, ri| {
                                                            let rf = (ri / raw_sum).clamp(0.0, 0.996) as f32;
                                                            el.child(
                                                                div()
                                                                    .absolute()
                                                                    .top_0()
                                                                    .bottom_0()
                                                                    .left(relative(rf))
                                                                    .w(px(2.5))
                                                                    .bg(rgb(0xf87171)),
                                                            )
                                                        })
                                                    })
                                                    // Interactive Marker pins (click to seek, Shift+Click / double-click to edit)
                                                    .children(self.markers.iter().enumerate().map(|(midx, m)| {
                                                        let mf = (m.sequence_time / raw_sum)
                                                            .clamp(0.0, 0.995)
                                                            as f32;
                                                        let m_time = m.sequence_time;
                                                        let m_label = m.label.clone();
                                                        let m_tc = format_timecode(m.sequence_time, seq_fps);
                                                        div()
                                                            .id(SharedString::from(format!("tl-pin-{midx}")))
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .left(relative(mf))
                                                            .w(px(6.0))
                                                            .cursor_pointer()
                                                            .flex()
                                                            .justify_center()
                                                            .tooltip(design::tooltip(format!(
                                                                "{m_label} ({m_tc}) · Click to seek, Shift+Click to edit"
                                                            )))
                                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                                cx.stop_propagation()
                                                            })
                                                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                                                cx.stop_propagation();
                                                                this.seek_sequence(m_time, false, cx);
                                                                if ev.modifiers().shift
                                                                    && let Some(cur) = this
                                                                        .markers
                                                                        .get(midx)
                                                                        .map(|x| x.label.clone())
                                                                {
                                                                    this.editing_marker_idx = Some(midx);
                                                                    this.marker_label_input.update(cx, |inp, cx| {
                                                                        inp.set_value(cur, window, cx);
                                                                        inp.focus(window, cx);
                                                                    });
                                                                    cx.notify();
                                                                }
                                                            }))
                                                            .child(
                                                                div()
                                                                    .w(px(2.0))
                                                                    .h_full()
                                                                    .bg(rgb(0x22d3ee)),
                                                            )
                                                    }))
                                                    // Red Playhead needle
                                                    .when(!self.clips.is_empty(), |el| {
                                                        el.child(
                                                            div()
                                                                .absolute()
                                                                .top_0()
                                                                .bottom_0()
                                                                .left(relative(playhead_frac))
                                                                .w(px(2.0))
                                                                .bg(rgb(0xef4444)),
                                                        )
                                                    })
                                            }),
                                    )
                                    // Interactive Markers strip (click to jump, × to delete)
                                    .when(!self.markers.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .flex_wrap()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child("Markers:"),
                                                )
                                                .children(self.markers.iter().enumerate().map(
                                                    |(midx, m)| {
                                                        let seq_t = m.sequence_time;
                                                        let label = format!(
                                                            "⚑ {} ({})",
                                                            m.label,
                                                            format_timecode(seq_t, seq_fps)
                                                        );
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "tl-marker-pill-{midx}"
                                                            )))
                                                            .px_2()
                                                            .py(px(2.0))
                                                            .rounded(design::radius::PILL)
                                                            .bg(design::chip::CYAN.bg)
                                                            .border(design::HAIRLINE)
                                                            .border_color(design::chip::CYAN.border)
                                                            .hover(|s| {
                                                                s.bg(design::c_rgba(0x06b6d438))
                                                            })
                                                            .cursor_pointer()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.seek_sequence(
                                                                        seq_t,
                                                                        this.is_playing,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(design::chip::CYAN.fg)
                                                                    .child(label),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "tl-marker-edit-{midx}"
                                                                        ),
                                                                    ))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .hover(|s| {
                                                                        s.text_color(rgb(0xfde68a))
                                                                    })
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, window, cx| {
                                                                            cx.stop_propagation();
                                                                            if let Some(m) = this.markers.get(midx) {
                                                                                let cur = m.label.clone();
                                                                                this.editing_marker_idx = Some(midx);
                                                                                this.marker_label_input.update(cx, |inp, cx| {
                                                                                    inp.set_value(cur, window, cx);
                                                                                    inp.focus(window, cx);
                                                                                });
                                                                                cx.notify();
                                                                            }
                                                                        },
                                                                    ))
                                                                    .child("✎"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "tl-marker-del-{midx}"
                                                                        ),
                                                                    ))
                                                                    .text_xs()
                                                                    .text_color(theme_muted)
                                                                    .hover(|s| {
                                                                        s.text_color(rgb(0xfca5a5))
                                                                    })
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            cx.stop_propagation();
                                                                            if this.reject_locked_edit(cx) {
                                                                                return;
                                                                            }
                                                                            if midx < this.markers.len() {
                                                                                this.history
                                                                                    .push_snapshot_with_markers(
                                                                                        &this.clips,
                                                                                        &this.markers,
                                                                                    );
                                                                                this.markers.remove(midx);
                                                                                cx.notify();
                                                                            }
                                                                        },
                                                                    ))
                                                                    .child("×"),
                                                            )
                                                    },
                                                )),
                                        )
                                        .when_some(self.editing_marker_idx, |box_el, midx| {
                                            box_el.child(
                                                div()
                                                    .w_full()
                                                    .mt_1()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(rgb(0xfde68a))
                                                            .child(format!("Edit Marker #{}:", midx + 1)),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(210.0))
                                                            .child(Input::new(&self.marker_label_input).small()),
                                                    )
                                                    .children(
                                                        [
                                                            ("cyan", "Cyan"),
                                                            ("blue", "Blue"),
                                                            ("green", "Green"),
                                                            ("yellow", "Yellow"),
                                                            ("red", "Red"),
                                                            ("magenta", "Magenta"),
                                                        ]
                                                        .into_iter()
                                                        .map(|(col_key, col_lbl)| {
                                                            let cur_col = self
                                                                .markers
                                                                .get(midx)
                                                                .map(|m| m.color.as_str())
                                                                .unwrap_or("cyan");
                                                            let b = Button::new(SharedString::from(format!(
                                                                "tl-mcol-{col_key}"
                                                            )))
                                                            .xsmall()
                                                            .label(col_lbl);
                                                            let b = if cur_col.eq_ignore_ascii_case(col_key) {
                                                                b.primary()
                                                            } else {
                                                                b.ghost()
                                                            };
                                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                                if this.reject_locked_edit(cx) {
                                                                    return;
                                                                }
                                                                if midx < this.markers.len() {
                                                                    this.history.push_snapshot_with_markers(
                                                                        &this.clips,
                                                                        &this.markers,
                                                                    );
                                                                    this.markers[midx].color =
                                                                        col_key.to_string();
                                                                    cx.notify();
                                                                }
                                                            }))
                                                        }),
                                                    )
                                                    .child(
                                                        Button::new("tl-marker-edit-save")
                                                            .primary()
                                                            .xsmall()
                                                            .label("Save")
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                let text = this
                                                                    .marker_label_input
                                                                    .read(cx)
                                                                    .value()
                                                                    .trim()
                                                                    .to_string();
                                                                if !text.is_empty()
                                                                    && midx < this.markers.len()
                                                                    && !this.reject_locked_edit(cx)
                                                                {
                                                                    this.history.push_snapshot_with_markers(
                                                                        &this.clips,
                                                                        &this.markers,
                                                                    );
                                                                    this.markers[midx].label = text;
                                                                }
                                                                this.editing_marker_idx = None;
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("tl-marker-edit-cancel")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Cancel")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.editing_marker_idx = None;
                                                                cx.notify();
                                                            })),
                                                    ),
                                            )
                                        })
                                    }),
                            ),
                    )
                    // ── MERGE / EXPORT SETTINGS PANEL (merges only; hidden when each clip is its own file)
                    .when(self.merges_clips, |el| el.child(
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
                            // Mode
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Stitch Mode:"),
                                    )
                                    .children(MergeMode::ALL.iter().copied().map(|m| {
                                        let active = self.mode == m;
                                        let btn = Button::new(SharedString::from(format!(
                                            "mmode-{m:?}"
                                        )))
                                        .xsmall()
                                        .label(m.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.mode = m;
                                            cx.notify();
                                        }))
                                    })),
                            )
                            // Smart conformance banner when clips differ from Clip #1
                            .when(
                                clip_count >= 2 && conformance.non_conforming_count() > 0,
                                |el| {
                                    let non_cnt = conformance.non_conforming_count();
                                    let ref_summary = conformance
                                        .target
                                        .as_ref()
                                        .map(|t| {
                                            format!(
                                                "Ref #{} ({}) · {}×{} {} @ {:.2} fps",
                                                conformance_ref_idx + 1,
                                                t.reference_file_name,
                                                t.width,
                                                t.height,
                                                t.video_codec.to_uppercase(),
                                                t.fps
                                            )
                                        })
                                        .unwrap_or_default();
                                    let diffs: Vec<String> = conformance
                                        .clips
                                        .iter()
                                        .filter(|c| !c.conforms)
                                        .take(4)
                                        .map(|c| {
                                            format!(
                                                "#{} {}: {}",
                                                c.clip_index + 1,
                                                c.file_name,
                                                c.mismatches.join(", ")
                                            )
                                        })
                                        .collect();

                                    el.child(
                                        div()
                                            .p_2()
                                            .rounded(px(6.0))
                                            .bg(design::banner::WARNING.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(design::banner::WARNING.border)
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
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(rgb(0xfcd34d))
                                                            .child(format!(
                                                                "Smart Conformance: {non_cnt} mismatched clip(s) · {ref_summary}"
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(
                                                                Button::new("merge-conform-dialog-btn")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .disabled(!can_merge)
                                                                    .label("Force Merge…")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.conformance_dialog_ref_idx =
                                                                                conformance_ref_idx;
                                                                            this.conformance_dialog_step =
                                                                                Some(1);
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                Button::new("merge-conform-btn")
                                                                    .primary()
                                                                    .xsmall()
                                                                    .disabled(!can_merge)
                                                                    .label(format!(
                                                                        "Conform {non_cnt} & Merge"
                                                                    ))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.conformance_dialog_ref_idx =
                                                                                conformance_ref_idx;
                                                                            this.start_conformance_merge(cx);
                                                                        },
                                                                    )),
                                                            ),
                                                    ),
                                            )
                                            .children(diffs.into_iter().map(|line| {
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .truncate()
                                                    .child(line)
                                            })),
                                    )
                                },
                            )
                            // Re-encode options
                            .when(self.mode == MergeMode::Reencode, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Codec Preset:"),
                                        )
                                        .children(MERGE_PRESETS.iter().copied().map(|p| {
                                            let active = self.preset == p;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mpreset-{p:?}"
                                            )))
                                            .xsmall()
                                            .label(p.display_name());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.preset = p;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Resolution:"),
                                        )
                                        .children(MergeResolution::ALL.iter().copied().map(|r| {
                                            let active = self.resolution == r;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mres-{r:?}"
                                            )))
                                            .xsmall()
                                            .label(r.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.resolution = r;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Transition:"),
                                        )
                                        .children(MergeTransition::ALL.iter().copied().map(|t| {
                                            let active = self.transition == t;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mtrans-{t:?}"
                                            )))
                                            .xsmall()
                                            .label(t.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.transition = t;
                                                cx.notify();
                                            }))
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(90.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Frame Rate:"),
                                        )
                                        .children(MERGE_FPS_OPTIONS.iter().copied().map(|f| {
                                            let active = self.fps == f;
                                            let btn = Button::new(SharedString::from(format!(
                                                "mfps-{f}"
                                            )))
                                            .xsmall()
                                            .label(format!("{f} fps"));
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.fps = f;
                                                cx.notify();
                                            }))
                                        })),
                                )
                            })
                            // Output name & Export button
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .pt_2()
                                    .border_t(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Output Name:"),
                                    )
                                    .child(
                                        div()
                                            .w(px(260.0))
                                            .child(Input::new(&self.output_stem_input).small()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .truncate()
                                            .child(format!("→ {output_preview}")),
                                    )
                                    .child(if self.is_merging {
                                        Button::new("merge-cancel-btn")
                                            .danger()
                                            .small()
                                            .label("Stop Export")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_merge(cx);
                                            }))
                                    } else {
                                        Button::new("merge-start-btn")
                                            .primary()
                                            .small()
                                            .disabled(!can_merge)
                                            .label("Merge & Export")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_merge(cx);
                                            }))
                                    }),
                            )
                            // Progress bar while merging
                            .when(self.is_merging, |el| {
                                let mut meta = Vec::new();
                                if let Some(s) = &self.speed_label {
                                    meta.push(s.clone());
                                }
                                if let Some(e) = &self.eta_label {
                                    meta.push(e.clone());
                                }
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div().flex_1().child(
                                                Progress::new("merge-progress").value(
                                                    (self.progress * 100.0).clamp(0.0, 100.0) as f32,
                                                ),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(format!(
                                                    "{:.0}%{}",
                                                    self.progress * 100.0,
                                                    if meta.is_empty() {
                                                        String::new()
                                                    } else {
                                                        format!("  ·  {}", meta.join(" · "))
                                                    }
                                                )),
                                        ),
                                )
                            }),
                    ))
                    // ── CLIP ORDER LIST ───────────────────────────────────────
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme_muted)
                                    .child("TIMELINE CLIPS  (Click a clip to jump to it)"),
                            )
                            .children({
                                // Swift's group editor rows show where each clip ends up: the
                                // merged file (blue) or the clip's own output file.
                                let merged_output_name = self
                                    .editing_group_id
                                    .and_then(|_| self.group_output_names.merged_name(&self.resolved_stem(cx)));
                                let row_edits_locked = self.edits_locked() || self.is_merging;
                                // The group itself must keep a clip; count what it holds, not the timeline.
                                let can_leave_group = self.group_baseline.as_ref().is_some_and(|b| b.clips.len() > 1);
                                self.clips.iter().enumerate().map(|(idx, clip)| {
                                let is_sel = self.selected_clip_id == Some(clip.id);
                                let total = self.clips.len();
                                let clip_id = clip.id;
                                let saved_in_group = self.is_saved_group_clip(clip_id);
                                let output_line = match &merged_output_name {
                                    Some(name) => Some((name.clone(), true)),
                                    None => self
                                        .group_output_names
                                        .per_clip
                                        .get(&clip_id)
                                        .map(|name| (name.clone(), false)),
                                };
                                let accent = rgb(0x93c5fd);
                                let color = SEGMENT_COLORS[idx % SEGMENT_COLORS.len()];
                                let offset = StitchingTimeline::clip_offset(&self.clips, idx);
                                let mut detail = vec![format_duration(clip.effective_duration())];
                                if let Some((w, h)) = clip.dimensions {
                                    detail.push(format!("{w}×{h}"));
                                }
                                if let Some(codec) = &clip.video_codec {
                                    detail.push(codec.to_uppercase());
                                }
                                if let Some(fps) = clip.fps {
                                    detail.push(format!("{fps:.2} fps"));
                                }
                                if clip.trim.start.is_some() || clip.trim.end.is_some() {
                                    detail.push(format!(
                                        "Trim {}–{}",
                                        format_duration(clip.trim_start()),
                                        format_duration(clip.trim_end())
                                    ));
                                }

                                div()
                                    .id(SharedString::from(format!("mclip-row-{}", clip.id)))
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(design::radius::MD)
                                    .bg(if is_sel {
                                        design::surface::CARD_SELECTED
                                    } else {
                                        design::surface::CARD
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if is_sel {
                                        design::ring::SELECTED
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .shadow(if is_sel {
                                        design::shadow::card_selected()
                                    } else {
                                        design::shadow::card()
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_sequence(offset + 0.001, false, cx);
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
                                                    .w(px(10.0))
                                                    .h(px(28.0))
                                                    .rounded(px(3.0))
                                                    .bg(rgba(color)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .truncate()
                                                            .child(format!(
                                                                "#{:<2} {}",
                                                                idx + 1,
                                                                clip.file_name()
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .truncate()
                                                            .child(detail.join("  ·  ")),
                                                    )
                                                    .when_some(output_line, |el, (name, merged)| {
                                                        el.child(
                                                            div()
                                                                .text_xs()
                                                                .truncate()
                                                                .text_color(if merged { Hsla::from(accent) } else { theme_muted })
                                                                .when(merged, |el| el.font_weight(FontWeight::MEDIUM))
                                                                .child(format!("→ {name}")),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .when(saved_in_group, |el| {
                                                el.child(Self::clip_row_icon_button(
                                                    format!("mclip-info-{clip_id}"),
                                                    AmcIcon::Info,
                                                    "Show metadata",
                                                    accent,
                                                    true,
                                                    move |_, _, cx| cx.emit(MergeEvent::ShowClipMetadata(clip_id)),
                                                    cx,
                                                ))
                                                .child(Self::clip_row_icon_button(
                                                    format!("mclip-play-{clip_id}"),
                                                    AmcIcon::PlayCircle,
                                                    "Preview fullscreen",
                                                    accent,
                                                    true,
                                                    move |this, _, cx| {
                                                        this.pause_playback(cx);
                                                        cx.emit(MergeEvent::PlayClipFullscreen(clip_id));
                                                    },
                                                    cx,
                                                ))
                                            })
                                            .child(Self::clip_row_icon_button(
                                                format!("mclip-trim-{clip_id}"),
                                                AmcIcon::Scissors,
                                                "Trim clip in the timeline",
                                                accent,
                                                !row_edits_locked,
                                                move |this, _, cx| {
                                                    if let Some(i) = this.clips.iter().position(|c| c.id == clip_id) {
                                                        this.focus_clip_for_trim(i, cx);
                                                    }
                                                },
                                                cx,
                                            ))
                                            .when(saved_in_group, |el| {
                                                el.child(Self::clip_row_icon_button(
                                                    format!("mclip-out-{clip_id}"),
                                                    AmcIcon::FolderOutput,
                                                    if can_leave_group {
                                                        "Move out of group (keep in queue)"
                                                    } else {
                                                        "A group keeps at least one clip"
                                                    },
                                                    accent,
                                                    can_leave_group && !row_edits_locked,
                                                    move |this, _, cx| this.move_clip_out_of_group(clip_id, cx),
                                                    cx,
                                                ))
                                            })
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mclip-up-{}",
                                                    clip.id
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(idx == 0 || self.is_merging)
                                                .label("↑")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if idx > 0 {
                                                        this.move_clip(idx, idx - 1, cx);
                                                    }
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mclip-dn-{}",
                                                    clip.id
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(idx + 1 >= total || self.is_merging)
                                                .label("↓")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if idx + 1 < this.clips.len() {
                                                        this.move_clip(idx, idx + 1, cx);
                                                    }
                                                })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "mclip-rm-{}",
                                                    clip.id
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .disabled(self.is_merging)
                                                .label("✕")
                                                .tooltip("Remove from the timeline")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_clip(idx, cx);
                                                })),
                                            ),
                                    )
                            })
                            .collect::<Vec<_>>()
                            }),
                    ),
            )
            // Two-step Conformance ("Force") Merge modal dialog (Swift ConformanceMergeDialog)
            .when_some(self.conformance_dialog_step, |el, step| {
                let ref_idx = self
                    .conformance_dialog_ref_idx
                    .min(self.clips.len().saturating_sub(1));
                let dialog_report = analyze_conformance(&self.clips, ref_idx);
                let mismatched = dialog_report.non_conforming_count();
                let target_codec = dialog_report
                    .target
                    .as_ref()
                    .map(|t| t.video_codec.clone())
                    .unwrap_or_default();
                let target_summary = dialog_report
                    .target
                    .as_ref()
                    .map(|t| {
                        format!(
                            "{}×{} · {} · {:.2} fps · {} ch {}",
                            t.width,
                            t.height,
                            t.video_codec.to_uppercase(),
                            t.fps,
                            t.audio_channels.unwrap_or(0),
                            t.audio_codec
                                .as_deref()
                                .unwrap_or("none")
                                .to_uppercase()
                        )
                    })
                    .unwrap_or_else(|| "Unprobed reference clip".to_string());
                let codec_supported = !target_codec.is_empty()
                    && !matches!(
                        target_codec.to_ascii_lowercase().as_str(),
                        "braw" | "r3d" | "redcode" | "arriraw" | "xocn"
                    );

                el.child(
                    div()
                        .id("conformance-dialog-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(design::surface::SCRIM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.conformance_dialog_step = None;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id("conformance-dialog-card")
                                .w(px(580.0))
                                .max_h(px(540.0))
                                .p_4()
                                .rounded(design::radius::XL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::modal())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(if step == 1 {
                                                    "Force Merge — Step 1 of 2: Choose Reference Format"
                                                } else {
                                                    "Force Merge — Step 2 of 2: Review Conformance Plan"
                                                }),
                                        )
                                        .child(
                                            Button::new("conf-dlg-close")
                                                .ghost()
                                                .xsmall()
                                                .label("✕")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.conformance_dialog_step = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .when(step == 1, |el| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Select the clip whose resolution, frame rate, video codec, and audio format all mismatched clips will be conformed to. Matching clips are kept lossless via stream copy."),
                                    )
                                    .child(
                                        div()
                                            .id("conf-dlg-clips")
                                            .max_h(px(320.0))
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .children(self.clips.iter().enumerate().map(|(ci, clip)| {
                                                let active = ci == ref_idx;
                                                let dims = match clip.dimensions {
                                                    Some((w, h)) => format!("{w}×{h}"),
                                                    None => "?".into(),
                                                };
                                                let fps = clip
                                                    .fps
                                                    .map(|f| format!("{f:.2} fps"))
                                                    .unwrap_or_else(|| "? fps".into());
                                                let vcodec = clip
                                                    .video_codec
                                                    .as_deref()
                                                    .unwrap_or("?")
                                                    .to_uppercase();
                                                let acodec = clip
                                                    .audio_codec
                                                    .as_deref()
                                                    .unwrap_or("none")
                                                    .to_uppercase();
                                                div()
                                                    .id(("conf-ref-row", ci))
                                                    .px_3()
                                                    .py_2()
                                                    .rounded(design::radius::MD)
                                                    .bg(if active {
                                                        design::surface::CARD_SELECTED
                                                    } else {
                                                        design::surface::SUBSURFACE
                                                    })
                                                    .border(design::HAIRLINE)
                                                    .border_color(if active {
                                                        design::ring::SELECTED
                                                    } else {
                                                        design::ring::SUBTLE
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.conformance_dialog_ref_idx = ci;
                                                        cx.notify();
                                                    }))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .truncate()
                                                            .child(format!(
                                                                "{} #{} {}",
                                                                if active { "●" } else { "○" },
                                                                ci + 1,
                                                                clip.file_name()
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme_muted)
                                                            .child(format!(
                                                                "{dims} · {fps} · {vcodec} / {acodec}"
                                                            )),
                                                    )
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap_2()
                                            .child(
                                                Button::new("conf-s1-cancel")
                                                    .ghost()
                                                    .small()
                                                    .label("Cancel")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.conformance_dialog_step = None;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("conf-s1-next")
                                                    .primary()
                                                    .small()
                                                    .label("Next: Review Plan →")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.conformance_dialog_step = Some(2);
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                })
                                .when(step == 2, |el| {
                                    el.child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::ACCENT_SUBTLE)
                                            .text_xs()
                                            .text_color(rgb(0x93c5fd))
                                            .child(format!(
                                                "Reference (#{}): {target_summary}",
                                                ref_idx + 1
                                            )),
                                    )
                                    .when(!codec_supported, |el| {
                                        el.child(
                                            div()
                                                .px_3()
                                                .py_2()
                                                .rounded(design::radius::SM)
                                                .bg(rgba(0xef444422))
                                                .border(design::HAIRLINE)
                                                .border_color(rgba(0xef444466))
                                                .text_xs()
                                                .text_color(rgb(0xfca5a5))
                                                .child(format!(
                                                    "Target reference codec `{target_codec}` cannot be encoded directly by FFmpeg. Choose a different reference clip or use Re-encode mode."
                                                )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("conf-dlg-diffs")
                                            .max_h(px(280.0))
                                            .overflow_y_scroll()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .children(dialog_report.clips.iter().map(|c| {
                                                let ok = c.conforms;
                                                div()
                                                    .px_3()
                                                    .py_1p5()
                                                    .rounded(design::radius::SM)
                                                    .bg(design::surface::SUBSURFACE)
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .text_xs()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .child(format!(
                                                                "#{} {}",
                                                                c.clip_index + 1,
                                                                c.file_name
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_color(if ok {
                                                                rgb(0x86efac)
                                                            } else {
                                                                rgb(0xfcd34d)
                                                            })
                                                            .truncate()
                                                            .child(if ok {
                                                                "Already matches — stream copy".to_string()
                                                            } else {
                                                                format!(
                                                                    "Re-encode: {}",
                                                                    c.mismatches.join(", ")
                                                                )
                                                            }),
                                                    )
                                            })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                Button::new("conf-s2-back")
                                                    .ghost()
                                                    .small()
                                                    .label("← Choose Reference")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.conformance_dialog_step = Some(1);
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("conf-s2-run")
                                                    .primary()
                                                    .small()
                                                    .disabled(!codec_supported || !can_merge)
                                                    .label(format!(
                                                        "Conform {mismatched} Clip(s) & Merge"
                                                    ))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_conformance_merge(cx);
                                                    })),
                                            ),
                                    )
                                }),
                        ),
                )
            })
            // Unsaved group edits: Save / Discard / Cancel before leaving or replacing them
            .when_some(self.leave_prompt, |el, intent| {
                let group_name = self.resolved_stem(cx);
                let locked = self.edits_locked();
                let (save_label, discard_label) = match intent {
                    LeaveIntent::Back => ("Save to Group", "Discard Changes"),
                    LeaveIntent::Reopen(_) => ("Save & Reopen", "Discard & Reopen"),
                    LeaveIntent::SyncFromQueue => ("Save & Load Queue", "Discard & Load Queue"),
                    LeaveIntent::Replace => ("Save & Open Clips", "Discard & Open Clips"),
                };
                el.child(
                    div()
                        .id("leave-dialog-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(design::surface::SCRIM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_leave_prompt(cx)))
                        .child(
                            div()
                                .id("leave-dialog-card")
                                .w(px(460.0))
                                .p_4()
                                .rounded(design::radius::XL)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::modal())
                                .flex()
                                .flex_col()
                                .gap_3()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("Save timeline changes to \"{group_name}\"?")),
                                )
                                .child(div().text_xs().text_color(theme_muted).child(
                                    if locked {
                                        "The timeline has edits that aren't saved to the group. The group is encoding, so it can be saved when the encode finishes."
                                    } else {
                                        "The timeline has edits that aren't saved to the group. Discarding returns the timeline to the group as it was last saved."
                                    },
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(
                                            Button::new("leave-dlg-cancel")
                                                .ghost()
                                                .small()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_leave_prompt(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("leave-dlg-discard")
                                                .danger()
                                                .small()
                                                .label(discard_label)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.resolve_leave_prompt(false, window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("leave-dlg-save")
                                                .primary()
                                                .small()
                                                .disabled(locked || self.is_merging)
                                                .label(save_label)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.resolve_leave_prompt(true, window, cx);
                                                })),
                                        ),
                                ),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn group_baseline_detects_edits_that_save_to_group_writes() {
        let clip = |name: &str| {
            MergeClip::from_metadata(
                uuid::Uuid::new_v4(),
                PathBuf::from(format!("/card/{name}.mxf")),
                TrimPlan::default(),
                None,
            )
        };
        let clips = vec![clip("A"), clip("B")];
        let markers = vec![TimelineMarker::new(1.0, "Start")];
        let base = GroupBaseline {
            clips: clips.clone(),
            markers: markers.clone(),
            name: "Show".into(),
        };
        assert!(!base.differs_from(&clips, &markers, "Show"));

        // Probed metadata arriving later is not an edit.
        let mut probed = clips.clone();
        probed[0].source_duration = Some(12.0);
        assert!(!base.differs_from(&probed, &markers, "Show"));

        let mut trimmed = clips.clone();
        trimmed[1].trim = TrimPlan { start: Some(1.0), end: None };
        assert!(base.differs_from(&trimmed, &markers, "Show"));

        let reordered = vec![clips[1].clone(), clips[0].clone()];
        assert!(base.differs_from(&reordered, &markers, "Show"));
        assert!(base.differs_from(&clips[..1], &markers, "Show"));
        assert!(base.differs_from(&clips, &[], "Show"));
        assert!(base.differs_from(&clips, &markers, "Show 2"));
    }

    #[::core::prelude::v1::test]
    fn keyframe_alignment_keeps_an_untouched_group_clean() {
        let clip = |name: &str| {
            let mut c = MergeClip::from_metadata(
                uuid::Uuid::new_v4(),
                PathBuf::from(format!("/card/{name}.mts")),
                TrimPlan::default(),
                None,
            );
            c.source_duration = Some(10.0);
            c
        };
        let mut clips = vec![clip("A"), clip("B")];
        clips[0].trim.start = Some(1.2);
        let mut marker = TimelineMarker::new(10.8, "On B");
        marker.clip_id = Some(clips[1].id);
        marker.source_time = Some(2.0);
        let mut base = GroupBaseline {
            clips: clips.clone(),
            markers: vec![marker.clone()],
            name: "Show".into(),
        };
        let keyframes: HashMap<PathBuf, KeyframeIndex> = clips
            .iter()
            .map(|c| (c.path.clone(), KeyframeIndex::from_unsorted((0..10).map(f64::from).collect())))
            .collect();

        // The editor aligns its copy the way `align_stream_copy_trims` does.
        let mut editor_clips = clips.clone();
        for c in editor_clips.iter_mut() {
            StitchingTimeline::align_trims_to_keyframes(c, &keyframes[&c.path]);
        }
        let mut editor_markers = vec![marker];
        editor_markers.retain_mut(|m| m.resync_to_clips(&editor_clips));
        assert_eq!(editor_clips[0].trim.start, Some(1.0));
        assert!((editor_markers[0].sequence_time - 11.0).abs() < 1e-9);

        base.align_to_keyframes(None, &keyframes);
        assert!(!base.differs_from(&editor_clips, &editor_markers, "Show"));
    }

    #[::core::prelude::v1::test]
    fn baseline_forgets_a_moved_out_clip_and_reanchors_markers() {
        let clip = |name: &str| {
            let mut c = MergeClip::from_metadata(
                uuid::Uuid::new_v4(),
                PathBuf::from(format!("/card/{name}.mxf")),
                TrimPlan::default(),
                None,
            );
            c.source_duration = Some(10.0);
            c
        };
        let clips = vec![clip("A"), clip("B"), clip("C")];
        let anchored = |clip: &MergeClip, seq: f64, src: f64| {
            let mut m = TimelineMarker::new(seq, "Mark");
            m.clip_id = Some(clip.id);
            m.source_time = Some(src);
            m
        };
        let mut base = GroupBaseline {
            markers: vec![anchored(&clips[1], 12.0, 2.0), anchored(&clips[2], 23.0, 3.0)],
            clips: clips.clone(),
            name: "Show".into(),
        };
        base.forget_clip(clips[0].id);

        assert_eq!(base.clips.len(), 2);
        // Markers on the remaining clips move up with them.
        let times: Vec<f64> = base.markers.iter().map(|m| m.sequence_time).collect();
        assert_eq!(times, vec![2.0, 13.0]);

        // A marker on the clip that left goes with it.
        base.forget_clip(clips[1].id);
        assert_eq!(base.markers.len(), 1);
        assert_eq!(base.markers[0].sequence_time, 3.0);
    }

    #[::core::prelude::v1::test]
    fn merged_output_name_follows_group_renames_unless_the_group_has_its_own() {
        let names = GroupOutputNames {
            merged: Some("Show_2.mov".into()),
            merged_follows_name: true,
            resolved_name: "Show".into(),
            per_clip: HashMap::new(),
        };
        // Unchanged name keeps the resolved file name, collision suffix and all.
        assert_eq!(names.merged_name(" Show ").as_deref(), Some("Show_2.mov"));
        assert_eq!(names.merged_name("Finale").as_deref(), Some("Finale.mov"));

        let fixed = GroupOutputNames {
            merged_follows_name: false,
            ..names.clone()
        };
        assert_eq!(fixed.merged_name("Finale").as_deref(), Some("Show_2.mov"));

        let per_clip = GroupOutputNames {
            merged: None,
            ..names
        };
        assert_eq!(per_clip.merged_name("Finale"), None);
    }

    #[::core::prelude::v1::test]
    fn ruler_labels_land_about_115_px_apart_on_round_steps() {
        // 60 s over 760 px: 9 s per label → 10 s steps.
        assert_eq!(ruler_interval(60.0, 760.0), 10.0);
        // 10 min over 760 px: 91 s per label → 100 s steps.
        assert_eq!(ruler_interval(600.0, 760.0), 100.0);
        // 5 s over 1000 px: 0.58 s per label → 2 s steps (Swift's floor of one second).
        assert_eq!(ruler_interval(5.0, 1000.0), 2.0);
        // 2 h over 760 px: 1089 s per label → 2000 s steps.
        assert_eq!(ruler_interval(7200.0, 760.0), 2000.0);
    }

    #[::core::prelude::v1::test]
    fn shuttle_rate_label_shows_direction_and_half_steps() {
        assert_eq!(shuttle_rate_label(1.0), "1×");
        assert_eq!(shuttle_rate_label(1.5), "1.5×");
        assert_eq!(shuttle_rate_label(-3.0), "-3×");
    }

    #[::core::prelude::v1::test]
    fn nearest_merge_fps_picks_closest_standard_rate() {
        assert_eq!(nearest_merge_fps(23.976), 24);
        assert_eq!(nearest_merge_fps(25.0), 25);
        assert_eq!(nearest_merge_fps(29.97), 30);
        assert_eq!(nearest_merge_fps(50.0), 50);
        assert_eq!(nearest_merge_fps(59.94), 60);
    }

    #[::core::prelude::v1::test]
    fn merge_presets_cover_common_and_broadcast_codecs() {
        assert!(MERGE_PRESETS.contains(&ExportPreset::Vp9));
        assert!(MERGE_PRESETS.contains(&ExportPreset::CineForm));
        assert!(MERGE_PRESETS.contains(&ExportPreset::Proxy));
        assert!(MERGE_PRESETS.contains(&ExportPreset::XdcamHd422));
    }

    #[::core::prelude::v1::test]
    fn track_visual_style_cycles_through_all_modes() {
        assert_eq!(TrackVisualStyle::StripAndWave.next(), TrackVisualStyle::Strip);
        assert_eq!(TrackVisualStyle::Strip.next(), TrackVisualStyle::Wave);
        assert_eq!(TrackVisualStyle::Wave.next(), TrackVisualStyle::Color);
        assert_eq!(TrackVisualStyle::Color.next(), TrackVisualStyle::StripAndWave);
    }

    #[::core::prelude::v1::test]
    fn normalized_range_orders_clamps_and_rejects_degenerate_spans() {
        assert_eq!(normalized_range(Some(10.0), Some(4.0), 30.0), Some((4.0, 10.0)));
        assert_eq!(normalized_range(Some(-2.0), Some(50.0), 12.0), Some((0.0, 12.0)));
        assert_eq!(normalized_range(Some(5.0), Some(5.01), 30.0), None);
        assert_eq!(normalized_range(Some(5.0), None, 30.0), None);
    }
}
