use crate::design;
#[cfg(target_os = "macos")]
use crate::macos_metal::{LayerPlacement, MacMetalVideoHost};
use crate::mpv_preview::{
    PendingScrubState, TimecodeDisplayMode, TimelineDragMode, alpha_checkerboard_image,
    mpv_bgra_frame_to_render_image, png_bytes_to_render_image, render_audio_meter,
    trim_drag_update,
};
use amc_core::{
    AudioMeterSample, AudioMeterTrack, CropRect, KeyframeIndex, MAX_METER_CHANNELS, METER_FLOOR_DB,
    MarkerExportFormat, MediaAdjustments, MergeTransition, PlaybackLoudnessSnapshot,
    PlayerTimecodeDisplayMode, QueueItemId, ScreenshotSettings, ShortcutCommand, ShortcutMap,
    ShortcutScope, TimelineMarker, TrimEditor, TrimPlan, export_timeline_markers, format_duration,
    format_timecode, parse_timecode_jump,
};
use amc_media::{
    MediaBinaries, MpvPlayer, MpvState, PowerAssertionGuard, capture_frame_screenshot,
    extract_audio_meter_track_for_stream, extract_filmstrip_png,
    extract_playback_lufs_timeline_for_stream, extract_waveform_png_for_stream_channels,
    probe_keyframes,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FullscreenTrackMenu {
    Audio,
    Subtitle,
}

pub type TrimSyncCallback = Arc<dyn Fn(QueueItemId, TrimPlan) + Send + Sync>;
pub type PositionSyncCallback = Arc<dyn Fn(QueueItemId, f64) + Send + Sync>;
pub type VolumeSyncCallback = Arc<dyn Fn(f64, bool) + Send + Sync>;
/// Reports per-item loop toggles back to the queue.
pub type LoopSyncCallback = Arc<dyn Fn(QueueItemId, bool) + Send + Sync>;

/// Lightweight playlist entry for stepping through queue/group clips inside Fullscreen Player
/// (ported from Swift `FullscreenPlayerView.swift`).
#[derive(Debug, Clone)]
pub struct FullscreenPlaylistItem {
    pub item_id: QueueItemId,
    pub path: PathBuf,
    pub fps: Option<f64>,
    pub duration: Option<f64>,
    pub trim: TrimPlan,
    pub crop: Option<CropRect>,
    pub adjustments: Option<MediaAdjustments>,
    pub source_dimensions: Option<(u32, u32)>,
    pub source_timecode: Option<String>,
    pub audio_track_count: usize,
    pub audio_track_channels: Vec<u32>,
    pub subtitle_track_count: usize,
    pub audio_track_labels: Vec<String>,
    pub subtitle_track_labels: Vec<String>,
    pub has_alpha: bool,
    pub bit_depth: u8,
    /// False for audio-only media (black viewport, no still capture).
    pub has_video: bool,
    /// Per-item loop flag (Swift `VideoItem.loopPlayback`).
    pub loop_playback: bool,
}

pub struct FullscreenPlayerView {
    focus_handle: FocusHandle,
    item_id: QueueItemId,
    path: PathBuf,
    playlist: Vec<FullscreenPlaylistItem>,
    playlist_index: usize,
    pending_playlist_load: bool,
    audio_asset_generation: u64,
    auto_next: bool,
    loop_queue: bool,
    source_timecode: Option<String>,
    ffmpeg_path: Option<PathBuf>,
    output_dir: PathBuf,
    screenshot_settings: ScreenshotSettings,
    title: String,
    source_fps: f64,
    /// Video frame rate for the trim grid; `None` for audio-only or unknown-rate media.
    trim_fps: Option<f64>,
    /// Probed duration of the current item (0 when unknown), used while mpv has none yet.
    metadata_duration: f64,
    source_dimensions: Option<(u32, u32)>,
    crop: Option<CropRect>,
    adjustments: Option<MediaAdjustments>,
    bit_depth: u8,
    has_alpha: bool,
    has_video: bool,
    audio_track_count: usize,
    audio_track_labels: Vec<String>,
    audio_track_channels: Vec<u32>,
    selected_audio_track: Option<usize>,
    subtitle_track_count: usize,
    subtitle_track_labels: Vec<String>,
    selected_subtitle_track: Option<usize>,
    open_track_menu: Option<FullscreenTrackMenu>,
    controls_visible: bool,
    controls_pinned: bool,
    controls_hovered: bool,
    cursor_hide_zone_active: bool,
    last_activity_at: Instant,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    volume_dragging: bool,
    volume_slider_bounds: Rc<Cell<Bounds<Pixels>>>,
    timeline_drag: TimelineDragMode,
    pending_scrub: Arc<Mutex<PendingScrubState>>,
    last_drag_target: Option<f64>,
    resume_after_drag: bool,
    loop_enabled: bool,
    on_loop_changed: Option<LoopSyncCallback>,
    show_audio_meter: bool,
    timecode_mode: TimecodeDisplayMode,
    player: Option<Arc<Mutex<MpvPlayer>>>,
    native_metal: bool,
    #[cfg(target_os = "macos")]
    metal_host: Option<Rc<MacMetalVideoHost>>,
    init_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    filmstrip: Option<Arc<RenderImage>>,
    waveform: Option<Arc<RenderImage>>,
    audio_meter: Option<AudioMeterTrack>,
    session_lufs: Option<Vec<PlaybackLoudnessSnapshot>>,
    peak_hold_db: [f32; MAX_METER_CHANNELS],
    notice: Option<String>,
    state: MpvState,
    trim: TrimPlan,
    shortcuts: ShortcutMap,
    volume_pct: f64,
    muted: bool,
    show_hud: bool,
    on_trim_changed: Option<TrimSyncCallback>,
    on_position_sync: Option<PositionSyncCallback>,
    on_volume_sync: Option<VolumeSyncCallback>,
    tc_jump_active: bool,
    tc_jump_buffer: String,
    keyframes: KeyframeIndex,
    markers: Vec<(f64, String)>,
    precision_scrub_anchor: Option<(f64, f64)>,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    _power_guard: Option<PowerAssertionGuard>,
    _poll_task: Option<Task<()>>,
}

impl FullscreenPlayerView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        item_id: QueueItemId,
        path: PathBuf,
        fps: Option<f64>,
        duration: Option<f64>,
        trim: TrimPlan,
        ffmpeg_path: Option<PathBuf>,
        on_trim_changed: Option<TrimSyncCallback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Player")
            .to_string();
        let trim_fps = fps.filter(|f| f.is_finite() && *f > 0.0);
        let source_fps = trim_fps.unwrap_or(25.0);

        #[cfg(target_os = "macos")]
        let (metal_host, player_res) = {
            if let Some(host) = MacMetalVideoHost::attach(window, LayerPlacement::Below, 0.0, false)
            {
                let host = Rc::new(host);
                let keepalive = host.create_keepalive();
                match unsafe {
                    MpvPlayer::new_with_metal_layer(
                        host.metal_layer_ptr(),
                        Some(Box::new(keepalive)),
                    )
                } {
                    Ok(p) => (Some(host), Ok(p)),
                    Err(_) => {
                        drop(host);
                        (None, MpvPlayer::new())
                    }
                }
            } else {
                (None, MpvPlayer::new())
            }
        };
        #[cfg(not(target_os = "macos"))]
        let player_res = MpvPlayer::new();

        let native_metal = player_res
            .as_ref()
            .map(|p| p.is_native_metal())
            .unwrap_or(false);

        let (player, init_error) = match player_res {
            Ok(mut p) => {
                if let Err(err) = p.load_file_at(&path, trim.start) {
                    (Some(Arc::new(Mutex::new(p))), Some(err.to_string()))
                } else {
                    (Some(Arc::new(Mutex::new(p))), None)
                }
            }
            Err(e) => (None, Some(e.to_string())),
        };

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let metadata_duration = duration.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
        let initial_state = MpvState {
            position: trim.start.unwrap_or(0.0),
            duration: metadata_duration,
            paused: false,
            ..Default::default()
        };

        let mut view = Self {
            focus_handle,
            item_id,
            path: path.clone(),
            playlist: Vec::new(),
            playlist_index: 0,
            pending_playlist_load: false,
            audio_asset_generation: 0,
            auto_next: false,
            loop_queue: false,
            source_timecode: None,
            ffmpeg_path: ffmpeg_path.clone(),
            output_dir: path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".")),
            screenshot_settings: ScreenshotSettings::default(),
            title,
            source_fps,
            trim_fps,
            metadata_duration,
            source_dimensions: None,
            crop: None,
            adjustments: None,
            bit_depth: 8,
            has_alpha: false,
            has_video: true,
            audio_track_count: 0,
            audio_track_labels: Vec::new(),
            audio_track_channels: Vec::new(),
            selected_audio_track: None,
            subtitle_track_count: 0,
            subtitle_track_labels: Vec::new(),
            selected_subtitle_track: None,
            open_track_menu: None,
            controls_visible: true,
            controls_pinned: false,
            controls_hovered: false,
            cursor_hide_zone_active: false,
            last_activity_at: Instant::now(),
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            volume_dragging: false,
            volume_slider_bounds: Rc::new(Cell::new(Bounds::default())),
            timeline_drag: TimelineDragMode::None,
            pending_scrub: Arc::new(Mutex::new(PendingScrubState::default())),
            last_drag_target: None,
            resume_after_drag: false,
            loop_enabled: false,
            on_loop_changed: None,
            show_audio_meter: true,
            timecode_mode: TimecodeDisplayMode::Smpte,
            player,
            native_metal,
            #[cfg(target_os = "macos")]
            metal_host,
            init_error,
            current_frame: None,
            filmstrip: None,
            waveform: None,
            audio_meter: None,
            session_lufs: None,
            peak_hold_db: [METER_FLOOR_DB; MAX_METER_CHANNELS],
            notice: None,
            _power_guard: if !initial_state.paused {
                Some(PowerAssertionGuard::acquire("Fullscreen video playback"))
            } else {
                None
            },
            state: initial_state,
            trim,
            shortcuts: ShortcutMap::default(),
            volume_pct: 100.0,
            muted: false,
            show_hud: true,
            on_trim_changed,
            on_position_sync: None,
            on_volume_sync: None,
            tc_jump_active: false,
            tc_jump_buffer: String::new(),
            keyframes: KeyframeIndex::default(),
            markers: Vec::new(),
            precision_scrub_anchor: None,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            _poll_task: None,
        };

        if view.player.is_some() {
            view.start_render_loop(cx);
        }

        view.spawn_clip_assets(cx);

        view
    }

    pub fn is_native_metal(&self) -> bool {
        self.native_metal
    }

    /// Extracts filmstrip, waveform, stereo audio meter, and session LUFS for the current clip
    /// (guarded by `expected_item_id` so playlist steps never race with stale extractions).
    fn retry_playback(&mut self, cx: &mut Context<Self>) {
        self.init_error = None;
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            if let Err(err) = guard.load_file_at(&self.path, self.trim.start) {
                self.init_error = Some(err.to_string());
            }
        } else {
            let created = {
                #[cfg(target_os = "macos")]
                if let Some(host) = &self.metal_host {
                    unsafe {
                        MpvPlayer::new_with_metal_layer(
                            host.metal_layer_ptr(),
                            Some(Box::new(host.create_keepalive())),
                        )
                    }
                    .or_else(|_| MpvPlayer::new())
                } else {
                    MpvPlayer::new()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    MpvPlayer::new()
                }
            };
            match created {
                Ok(mut p) => {
                    self.native_metal = p.is_native_metal();
                    #[cfg(target_os = "macos")]
                    if !self.native_metal
                        && let Some(host) = self.metal_host.take()
                    {
                        host.set_hidden(true);
                    }
                    if let Err(err) = p.load_file_at(&self.path, self.trim.start) {
                        self.init_error = Some(err.to_string());
                    } else {
                        let _ = p.set_volume(self.volume_pct);
                        let _ = p.set_muted(self.muted);
                        if let Some(adj) = &self.adjustments {
                            p.apply_media_adjustments(adj);
                        }
                        self.player = Some(Arc::new(Mutex::new(p)));
                        self.start_render_loop(cx);
                    }
                }
                Err(err) => {
                    self.init_error = Some(err.to_string());
                }
            }
        }
        self.spawn_clip_assets(cx);
        cx.notify();
    }

    fn spawn_clip_assets(&mut self, cx: &mut Context<Self>) {
        let Some(ffmpeg) = self.ffmpeg_path.clone() else {
            return;
        };
        self.audio_asset_generation = self.audio_asset_generation.wrapping_add(1);
        let expected_gen = self.audio_asset_generation;
        let expected_id = self.item_id;
        let path = self.path.clone();
        let duration = (self.state.duration > 0.0).then_some(self.state.duration);

        let clip_for_strip = path.clone();
        let ff_for_strip = ffmpeg.clone();
        cx.spawn(async move |this, cx| {
            let strip = cx
                .background_executor()
                .spawn(async move {
                    extract_filmstrip_png(&ff_for_strip, &clip_for_strip, duration, 12, 128, 72)
                        .ok()
                        .and_then(|png| png_bytes_to_render_image(&png))
                })
                .await;
            if let Some(img) = strip {
                let _ = this.update(cx, |view, cx| {
                    if view.item_id == expected_id && view.audio_asset_generation == expected_gen {
                        view.filmstrip = Some(img);
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        let clip_for_wave = path.clone();
        let ff_for_wave = ffmpeg.clone();
        let audio_stream_idx = self.selected_audio_track.and_then(|n| n.checked_sub(1));
        let active_channels = self
            .audio_track_channels
            .get(audio_stream_idx.unwrap_or(0))
            .copied()
            .unwrap_or(2)
            .clamp(1, MAX_METER_CHANNELS as u32);
        let wave_h = if active_channels <= 2 {
            64
        } else if active_channels <= 4 {
            80
        } else {
            96
        };
        cx.spawn(async move |this, cx| {
            let wave = cx
                .background_executor()
                .spawn(async move {
                    extract_waveform_png_for_stream_channels(
                        &ff_for_wave,
                        &clip_for_wave,
                        audio_stream_idx,
                        active_channels,
                        1280,
                        wave_h,
                        false,
                        1.0,
                    )
                    .ok()
                    .and_then(|png| png_bytes_to_render_image(&png))
                })
                .await;
            if let Some(img) = wave {
                let _ = this.update(cx, |view, cx| {
                    if view.item_id == expected_id && view.audio_asset_generation == expected_gen {
                        view.waveform = Some(img);
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        let ffmpeg_lufs = ffmpeg.clone();
        let path_lufs = path.clone();
        let ffmpeg_kf = ffmpeg.clone();
        let path_kf = path.clone();
        cx.spawn(async move |this, cx| {
            let track = cx
                .background_executor()
                .spawn(async move {
                    extract_audio_meter_track_for_stream(
                        &ffmpeg,
                        &path,
                        audio_stream_idx,
                        Some(active_channels),
                        50,
                    )
                    .ok()
                })
                .await;
            if let Some(meter) = track {
                let _ = this.update(cx, |view, cx| {
                    if view.item_id == expected_id && view.audio_asset_generation == expected_gen {
                        view.audio_meter = Some(meter);
                        view.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let lufs = cx
                .background_executor()
                .spawn(async move {
                    extract_playback_lufs_timeline_for_stream(
                        &ffmpeg_lufs,
                        &path_lufs,
                        audio_stream_idx,
                        Some(2),
                    )
                    .ok()
                })
                .await;
            if let Some(timeline) = lufs {
                let _ = this.update(cx, |view, cx| {
                    if view.item_id == expected_id && view.audio_asset_generation == expected_gen {
                        view.session_lufs = Some(timeline);
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        // Probe packet-level I-frame keyframes via sibling ffprobe off the UI thread.
        cx.spawn(async move |this, cx| {
            let kf = cx
                .background_executor()
                .spawn(async move {
                    let ffprobe = ffmpeg_kf
                        .parent()
                        .map(|dir| {
                            let name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
                            dir.join(name)
                        })
                        .filter(|p| p.is_file())
                        .or_else(|| MediaBinaries::discover().ffprobe)?;
                    probe_keyframes(&ffprobe, &path_kf).ok()
                })
                .await;
            if let Some(index) = kf {
                let _ = this.update(cx, |view, cx| {
                    if view.item_id == expected_id && view.audio_asset_generation == expected_gen {
                        view.keyframes = index;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn start_render_loop(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone() else {
            return;
        };
        let pending_scrub = self.pending_scrub.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut seek_in_flight: Option<Instant> = None;
            let mut last_paused = false;
            loop {
                let is_busy = seek_in_flight.is_some()
                    || pending_scrub
                        .lock()
                        .map(|g| g.dragging || g.seek.is_some() || g.set_paused.is_some())
                        .unwrap_or(false);
                let sleep_ms = if is_busy {
                    8
                } else if !last_paused {
                    16
                } else {
                    33
                };
                cx.background_executor()
                    .timer(Duration::from_millis(sleep_ms))
                    .await;

                let p = player.clone();
                let scrub_bg = pending_scrub.clone();
                let in_flight_now = seek_in_flight;
                let tick = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(guard) = p.lock() else {
                            return None;
                        };
                        guard.drain_events();

                        let mut next_in_flight = in_flight_now;
                        if let Some(started) = next_in_flight
                            && (!guard.is_seeking()
                                || started.elapsed() >= Duration::from_millis(90))
                        {
                            next_in_flight = None;
                        }

                        let (seek_req, pause_req, is_dragging, surface_size_req) = scrub_bg
                            .lock()
                            .map(|mut g| {
                                let dragging = g.dragging;
                                let pause = g.set_paused.take();
                                #[cfg(target_os = "macos")]
                                let surface_size = g.surface_size.take();
                                #[cfg(not(target_os = "macos"))]
                                let surface_size: Option<(u32, u32)> = None;
                                let allow_seek = match g.seek {
                                    Some((_, true)) => true,
                                    Some((_, false)) => next_in_flight.is_none(),
                                    None => false,
                                };
                                let seek = if allow_seek { g.seek.take() } else { None };
                                (seek, pause, dragging, surface_size)
                            })
                            .unwrap_or((None, None, false, None));

                        #[cfg(target_os = "macos")]
                        if let Some((dw, dh)) = surface_size_req {
                            guard.set_native_surface_size(dw, dh);
                        }
                        #[cfg(not(target_os = "macos"))]
                        let _ = surface_size_req;

                        if let Some(paused) = pause_req {
                            let _ = guard.set_paused(paused);
                        }
                        if let Some((target, exact)) = seek_req {
                            let res = if exact {
                                guard.seek_absolute(target)
                            } else {
                                guard.seek_scrub_fast(target)
                            };
                            if res.is_ok() {
                                next_in_flight = Some(Instant::now());
                            }
                        }

                        let state = guard.state();
                        let frame = if guard.is_native_metal() {
                            None
                        } else {
                            let (rw, rh) = if is_dragging { (854, 480) } else { (1280, 720) };
                            if guard.has_frame_update() {
                                guard
                                    .render_bgra(rw, rh)
                                    .ok()
                                    .and_then(mpv_bgra_frame_to_render_image)
                            } else {
                                None
                            }
                        };
                        if !guard.is_seeking() && (frame.is_some() || guard.is_native_metal()) {
                            next_in_flight = None;
                        }
                        Some((state, frame, next_in_flight))
                    })
                    .await;

                let Some((mut state, frame, next_in_flight)) = tick else {
                    break;
                };
                seek_in_flight = next_in_flight;
                last_paused = state.paused;

                let ok = this.update(cx, |view, cx| {
                    let newly_loaded = state.file_loaded && !view.state.file_loaded;
                    if newly_loaded {
                        let p_diag = view.player.as_ref().map(Arc::downgrade);
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(250))
                                .await;
                            #[cfg(target_os = "macos")]
                            if this
                                .update(cx, |view, _| {
                                    if let Some(h) = &view.metal_host {
                                        h.refresh_edr_state();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(1000))
                                .await;
                            let mpv_info = cx
                                .background_executor()
                                .spawn(async move {
                                    p_diag
                                        .and_then(|w| w.upgrade())
                                        .and_then(|p| {
                                            p.lock().ok().map(|g| g.debug_video_color_state())
                                        })
                                        .unwrap_or_default()
                                })
                                .await;
                            let _ = this.update(cx, |view, _| {
                                #[cfg(target_os = "macos")]
                                let layer_info = view
                                    .metal_host
                                    .as_ref()
                                    .map(|h| h.debug_layer_state())
                                    .unwrap_or_else(|| "no-metal-host".to_string());
                                #[cfg(not(target_os = "macos"))]
                                let layer_info = {
                                    let _ = view;
                                    String::new()
                                };
                                tracing::debug!(
                                    "Fullscreen MPV color state: {mpv_info} | {layer_info}"
                                );
                            });
                        })
                        .detach();
                    }
                    let has_pending_seek = view
                        .pending_scrub
                        .lock()
                        .map(|g| g.seek.is_some())
                        .unwrap_or(false);
                    // mpv reports no playhead until the clip has loaded; keep the position it
                    // opens at, so the playhead doesn't jump to 0 and I/O don't mark 0.
                    if view.timeline_drag != TimelineDragMode::None
                        || has_pending_seek
                        || !state.file_loaded
                        || !state.position_known
                    {
                        state.position = view.state.position;
                    }
                    let state_changed = (view.state.position - state.position).abs() > 0.015
                        || view.state.paused != state.paused
                        || (view.state.speed - state.speed).abs() > 0.01
                        || view.state.reverse != state.reverse
                        || (view.state.duration - state.duration).abs() > 0.05;
                    view.state = state;
                    let peak_changed = view.audio_meter.as_ref().is_some_and(|meter| {
                        crate::player_core::update_peak_hold_bars(
                            &mut view.peak_hold_db,
                            meter,
                            view.state.paused,
                            view.state.position,
                        )
                    });
                    let end_target = view
                        .trim
                        .end
                        .unwrap_or(view.state.duration)
                        .max(0.0);
                    if view.pending_playlist_load
                        && view.state.file_loaded
                        && (end_target <= 0.25 || view.state.position < end_target - 0.12)
                    {
                        view.pending_playlist_load = false;
                    }
                    if view.auto_next
                        && !view.loop_enabled
                        && view.playlist.len() > 1
                        && !view.state.paused
                        && view.state.file_loaded
                        && !view.pending_playlist_load
                        && end_target > 0.25
                        && view.state.position >= end_target - 0.12
                    {
                        view.step_playlist(1, cx);
                        return;
                    }
                    // Keep display awake ONLY while actively playing (Swift FullscreenPlayerView parity).
                    if !view.state.paused && view._power_guard.is_none() {
                        view._power_guard = Some(PowerAssertionGuard::acquire(
                            "Fullscreen video playback",
                        ));
                    } else if view.state.paused && view._power_guard.is_some() {
                        view._power_guard = None;
                    }
                    // Auto-hide top/bottom bars after 3s of inactivity during active playback,
                    // suppressing hide while the cursor hovers over any control bar.
                    let should_hide = !view.state.paused
                        && !view.controls_pinned
                        && !view.controls_hovered
                        && !view.tc_jump_active
                        && view.open_track_menu.is_none()
                        && view.timeline_drag == TimelineDragMode::None
                        && !view.volume_dragging
                        && view.last_activity_at.elapsed() >= Duration::from_secs(3);
                    let mut vis_changed = false;
                    if should_hide && view.controls_visible {
                        view.controls_visible = false;
                        vis_changed = true;
                    } else if view.state.paused && !view.controls_visible {
                        view.controls_visible = true;
                        vis_changed = true;
                    }
                    if let Some(img) = frame {
                        view.current_frame = Some(img);
                        cx.notify();
                    } else if state_changed || peak_changed || vis_changed {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });
        self._poll_task = Some(task);
    }

    fn wake_controls(&mut self, cx: &mut Context<Self>) {
        self.last_activity_at = Instant::now();
        if !self.controls_visible {
            self.controls_visible = true;
            cx.notify();
        }
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        self.last_activity_at = Instant::now();
        self.controls_visible = true;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.toggle_pause();
            self.state = guard.state();
        }
        cx.notify();
    }

    fn shuttle_jkl(&mut self, dir: i8, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let _ = guard.shuttle_jkl(dir);
            self.state = guard.state();
        }
        cx.notify();
    }

    /// Progressive slow shuttle stepping `[0.75, 0.5, 0.25, 0.1]` (Swift `PreviewPlayerController.swift`).
    fn set_slow_shuttle(&mut self, reverse: bool, cx: &mut Context<Self>) {
        const SLOW_STEPS: [f64; 4] = [0.75, 0.5, 0.25, 0.1];
        let same_dir = !self.state.paused && self.state.reverse == reverse;
        let next_speed = if same_dir {
            SLOW_STEPS
                .iter()
                .copied()
                .find(|&s| s < self.state.speed - 0.02)
                .unwrap_or(SLOW_STEPS[SLOW_STEPS.len() - 1])
        } else {
            SLOW_STEPS[0]
        };
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let _ = guard.set_reverse(reverse);
            let _ = guard.set_speed(next_speed);
            let _ = guard.set_paused(false);
            self.state = guard.state();
        }
        self.notice = Some(if reverse {
            format!("Shuttle −{next_speed}×")
        } else {
            format!("Shuttle +{next_speed}×")
        });
        cx.notify();
    }

    /// Computes the exact `(left, top, width, height)` in pixels of the letterboxed/pillarboxed
    /// video frame inside `fs-video-canvas` (respecting 90°/270° rotation), so alpha checkerboard
    /// and crop preview overlays align precisely with the video picture instead of black bars.
    fn picture_rect_in_canvas(&self) -> Option<(f32, f32, f32, f32)> {
        let b = self.canvas_bounds.get();
        let cw: f32 = b.size.width.into();
        let ch: f32 = b.size.height.into();
        if cw < 8.0 || ch < 8.0 {
            return None;
        }
        let (raw_w, raw_h) = self.source_dimensions.unwrap_or((16, 9));
        let swapped = self
            .adjustments
            .as_ref()
            .is_some_and(|a| matches!(a.rotation, amc_core::VideoRotation::Clockwise90 | amc_core::VideoRotation::CounterClockwise90));
        let (vw, vh) = if swapped {
            (raw_h.max(1) as f32, raw_w.max(1) as f32)
        } else {
            (raw_w.max(1) as f32, raw_h.max(1) as f32)
        };
        let video_aspect = vw / vh;
        let canvas_aspect = cw / ch;
        let (pw, ph) = if canvas_aspect > video_aspect {
            (ch * video_aspect, ch)
        } else {
            (cw, cw / video_aspect)
        };
        Some(((cw - pw) * 0.5, (ch - ph) * 0.5, pw, ph))
    }

    pub fn set_initial_preferences(
        &mut self,
        tc_mode: PlayerTimecodeDisplayMode,
        volume_pct: f64,
        muted: bool,
        on_volume_sync: Option<VolumeSyncCallback>,
        cx: &mut Context<Self>,
    ) {
        self.timecode_mode = TimecodeDisplayMode::from_setting(tc_mode);
        self.volume_pct = volume_pct.clamp(0.0, 150.0);
        self.muted = muted;
        self.on_volume_sync = on_volume_sync;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_volume(self.volume_pct);
            let _ = guard.set_muted(self.muted);
        }
        cx.notify();
    }

    fn step_frame(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = if forward {
                guard.frame_step()
            } else {
                guard.frame_back_step()
            };
            self.state = guard.state();
        }
        cx.notify();
    }

    fn queue_seek(&mut self, secs: f64, exact: bool, cx: &mut Context<Self>) {
        let clamped = if secs.is_finite() {
            let max_d = self.state.duration.max(secs).max(0.0);
            secs.clamp(0.0, max_d)
        } else {
            0.0
        };
        self.state.position = clamped;
        if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.seek = Some((clamped, exact));
        }
        cx.notify();
    }

    fn seek_absolute(&mut self, secs: f64, cx: &mut Context<Self>) {
        self.queue_seek(secs, true, cx);
    }

    fn apply_trim(&mut self, next: TrimPlan, cx: &mut Context<Self>) {
        self.trim = next;
        self.sync_trim(cx);
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.loop_enabled = !self.loop_enabled;
        self.apply_playback_loop();
        if let Some(slot) = self.playlist.get_mut(self.playlist_index)
            && slot.item_id == self.item_id
        {
            slot.loop_playback = self.loop_enabled;
        }
        if let Some(cb) = &self.on_loop_changed {
            cb(self.item_id, self.loop_enabled);
        }
        self.notice = Some(if self.loop_enabled {
            "Loop: On".into()
        } else {
            "Loop: Off".into()
        });
        cx.notify();
    }

    /// Loops the trim range, or the whole file when untrimmed, while the item's loop flag is on.
    /// A looping item also holds Auto Next (Swift `handlePlaybackDidFinish`).
    fn apply_playback_loop(&self) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                self.trim.start,
                self.trim.end,
                self.known_duration(),
            );
        }
    }

    /// Reports loop toggles back to the queue item.
    pub fn with_loop_sync(mut self, on_loop_changed: LoopSyncCallback) -> Self {
        self.on_loop_changed = Some(on_loop_changed);
        self
    }

    fn update_timeline_drag(&mut self, rel_frac: f64, cx: &mut Context<Self>) {
        let dur = self.state.duration.max(0.0);
        if dur <= 0.0 {
            return;
        }
        if !self.state.paused && !self.resume_after_drag {
            self.resume_after_drag = true;
            self.state.paused = true;
            if let Ok(mut pending) = self.pending_scrub.lock() {
                pending.set_paused = Some(true);
                pending.dragging = true;
            }
        } else if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.dragging = true;
        }
        let target = rel_frac.clamp(0.0, 1.0) * dur;
        if let Some((trim, seek)) =
            trim_drag_update(self.timeline_drag, target, &self.trim, &self.trim_editor())
        {
            self.trim = trim;
            self.last_drag_target = Some(seek);
            self.queue_seek(seek, false, cx);
        } else if self.timeline_drag == TimelineDragMode::Scrub {
            self.last_drag_target = Some(target);
            self.queue_seek(target, false, cx);
        }
    }

    /// Frame-grid trim rules for the current item (a 0.01 s grid for audio-only media).
    fn trim_editor(&self) -> TrimEditor {
        TrimEditor::with_frame_rate(self.known_duration().unwrap_or(0.0), self.trim_fps)
    }

    /// mpv's duration, or the probed one while mpv is still loading; `None` when neither is known.
    fn known_duration(&self) -> Option<f64> {
        [self.state.duration, self.metadata_duration]
            .into_iter()
            .find(|d| d.is_finite() && *d > 0.0)
    }

    fn finish_timeline_drag(&mut self, cx: &mut Context<Self>) {
        let mode = self.timeline_drag;
        self.timeline_drag = TimelineDragMode::None;
        self.precision_scrub_anchor = None;
        let final_target = self.last_drag_target.take();
        let should_resume = std::mem::take(&mut self.resume_after_drag);
        if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.dragging = false;
            if let Some(pos) = final_target {
                pending.seek = Some((pos, true));
            }
            if should_resume {
                pending.set_paused = Some(false);
            }
        }
        if matches!(
            mode,
            TimelineDragMode::TrimIn
                | TimelineDragMode::TrimOut
                | TimelineDragMode::PaintRange { .. }
                | TimelineDragMode::SlideWindow { .. }
                | TimelineDragMode::SymmetricTrim { .. }
        ) {
            let trim = self.trim.clone();
            self.apply_trim(trim, cx);
        } else {
            cx.notify();
        }
    }

    fn set_trim_in(&mut self, cx: &mut Context<Self>) {
        let editor = self.trim_editor();
        let (start, end) = editor.setting_in(editor.snap(self.state.position), self.trim.end);
        self.apply_trim(TrimPlan { start, end }, cx);
    }

    fn set_trim_out(&mut self, cx: &mut Context<Self>) {
        let editor = self.trim_editor();
        let (start, end) = editor.setting_out(editor.snap(self.state.position), self.trim.start);
        self.apply_trim(TrimPlan { start, end }, cx);
    }

    fn clear_trim(&mut self, cx: &mut Context<Self>) {
        self.apply_trim(TrimPlan::default(), cx);
    }

    pub fn with_screenshot_config(
        mut self,
        output_dir: PathBuf,
        settings: ScreenshotSettings,
    ) -> Self {
        self.output_dir = output_dir;
        self.screenshot_settings = settings;
        self
    }

    pub fn with_shortcuts(mut self, shortcuts: ShortcutMap) -> Self {
        self.shortcuts = shortcuts;
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_media_context(
        mut self,
        dimensions: Option<(u32, u32)>,
        crop: Option<CropRect>,
        adjustments: Option<MediaAdjustments>,
        bit_depth: u8,
        has_alpha: bool,
        audio_tracks: usize,
        subtitle_tracks: usize,
    ) -> Self {
        self.source_dimensions = dimensions;
        self.crop = crop;
        self.bit_depth = bit_depth.max(8);
        self.has_alpha = has_alpha;
        self.audio_track_count = audio_tracks;
        self.subtitle_track_count = subtitle_tracks;
        if let Some(adj) = &adjustments
            && let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            guard.apply_media_adjustments(adj);
        }
        self.adjustments = adjustments;
        self
    }

    /// Sets named track labels for the Audio and Subtitle track dropdown menus.
    pub fn with_track_labels(
        mut self,
        audio_labels: Vec<String>,
        subtitle_labels: Vec<String>,
    ) -> Self {
        self.audio_track_labels = audio_labels;
        self.subtitle_track_labels = subtitle_labels;
        self
    }

    /// Sets per-stream audio channel counts and re-extracts the multi-channel meter & waveform
    /// when the primary stream is non-stereo (e.g. mono, 4ch, 5.1, 7.1).
    pub fn with_audio_track_channels(mut self, channels: Vec<u32>, cx: &mut Context<Self>) -> Self {
        let non_stereo = channels.first().copied().is_some_and(|c| c != 2);
        self.audio_track_channels = channels;
        if non_stereo {
            self.spawn_clip_assets(cx);
        }
        self
    }

    /// Configures libmpv playback for an imported numbered image sequence (`mf://...`)
    /// with exact frame rate (`mf-fps`) and optional external linked audio (`audio-files`).
    pub fn with_sequence_playback(
        mut self,
        mf_url: PathBuf,
        fps: f64,
        external_audio: Option<PathBuf>,
        start_secs: Option<f64>,
    ) -> Self {
        self.source_fps = fps.clamp(1.0, 240.0);
        self.trim_fps = Some(self.source_fps);
        self.path = mf_url.clone();
        let start = start_secs.or(self.trim.start);
        self.state.position = start.unwrap_or(0.0);
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            if let Err(err) = guard.load_media_at(
                &mf_url,
                start,
                Some(self.source_fps),
                external_audio.as_deref(),
            ) {
                self.init_error = Some(err.to_string());
            } else {
                self.init_error = None;
                let _ = guard.set_playback_loop(
                    self.loop_enabled,
                    self.trim.start,
                    self.trim.end,
                    self.known_duration(),
                );
                // Loading resets mpv's filters and gain, so re-apply the clip's adjustments.
                if let Some(adj) = &self.adjustments {
                    guard.apply_media_adjustments(adj);
                }
            }
        }
        self
    }

    /// Seeks playback to an initial handoff playhead position (e.g. from the embedded Preview player),
    /// using `load_file_at` so libmpv starts at the exact timestamp without an async `loadfile` seek race.
    pub fn with_initial_position(mut self, start_secs: Option<f64>) -> Self {
        if let Some(secs) = start_secs.filter(|s| s.is_finite() && *s > 0.05) {
            self.state.position = secs;
            if let Some(player) = &self.player
                && let Ok(mut guard) = player.lock()
            {
                let _ = guard.load_file_at(&self.path, Some(secs));
                let _ = guard.set_playback_loop(
                    self.loop_enabled,
                    self.trim.start,
                    self.trim.end,
                    self.known_duration(),
                );
                // Loading resets mpv's filters and gain, so re-apply the clip's adjustments.
                if let Some(adj) = &self.adjustments {
                    guard.apply_media_adjustments(adj);
                }
            }
        }
        self
    }

    fn select_audio_track(&mut self, track: Option<usize>, cx: &mut Context<Self>) {
        self.selected_audio_track = track;
        self.open_track_menu = None;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_audio_track(track);
        }
        self.notice = Some(match track {
            None => "Audio Track: Auto".into(),
            Some(0) => "Audio Track: Off".into(),
            Some(n) => self
                .audio_track_labels
                .get(n.saturating_sub(1))
                .cloned()
                .unwrap_or_else(|| format!("Audio Track {n}/{}", self.audio_track_count)),
        });
        // Re-extract stream-specific waveform, VU meter, and session LUFS for the selected track
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
        if track == Some(0) {
            self.waveform = None;
            self.audio_meter = None;
            self.session_lufs = None;
        } else {
            self.spawn_clip_assets(cx);
        }
        cx.notify();
    }

    fn select_subtitle_track(&mut self, track: Option<usize>, cx: &mut Context<Self>) {
        self.selected_subtitle_track = track;
        self.open_track_menu = None;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_subtitle_track(track);
        }
        self.notice = Some(match track {
            None => "Subtitles: Off".into(),
            Some(n) => self
                .subtitle_track_labels
                .get(n.saturating_sub(1))
                .cloned()
                .unwrap_or_else(|| format!("Subtitle Track {n}/{}", self.subtitle_track_count)),
        });
        cx.notify();
    }

    fn set_volume_pct(&mut self, pct: f64, cx: &mut Context<Self>) {
        self.volume_pct = pct.clamp(0.0, 150.0);
        if self.muted && self.volume_pct > 0.0 {
            self.muted = false;
        }
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_muted(self.muted);
            let _ = guard.set_volume(self.volume_pct);
        }
        if let Some(cb) = &self.on_volume_sync {
            cb(self.volume_pct, self.muted);
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_muted(self.muted);
        }
        if let Some(cb) = &self.on_volume_sync {
            cb(self.volume_pct, self.muted);
        }
        self.notice = Some(if self.muted {
            "Audio Muted".into()
        } else {
            format!("Volume {:.0}%", self.volume_pct)
        });
        cx.notify();
    }

    fn adjust_volume(&mut self, delta: f64, cx: &mut Context<Self>) {
        self.volume_pct = (self.volume_pct + delta).clamp(0.0, 150.0);
        if self.muted && self.volume_pct > 0.0 {
            self.muted = false;
        }
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_muted(self.muted);
            let _ = guard.set_volume(self.volume_pct);
        }
        if let Some(cb) = &self.on_volume_sync {
            cb(self.volume_pct, self.muted);
        }
        self.notice = Some(format!("Volume {:.0}%", self.volume_pct));
        cx.notify();
    }

    fn export_markers_edl(&mut self, cx: &mut Context<Self>) {
        if self.markers.is_empty() {
            return;
        }
        let stem = self
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("clip");
        let target_dir = if !self.output_dir.as_os_str().is_empty() {
            self.output_dir.clone()
        } else {
            self.path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
        };
        let _ = std::fs::create_dir_all(&target_dir);
        let edl_path = target_dir.join(format!("{stem}_markers.edl"));
        let timeline_markers: Vec<TimelineMarker> = self
            .markers
            .iter()
            .map(|(ts, label)| TimelineMarker::new(*ts, label.clone()))
            .collect();
        let edl = export_timeline_markers(
            &[],
            &timeline_markers,
            MergeTransition::Cut,
            &self.title,
            self.source_fps,
            MarkerExportFormat::Cmx3600Edl,
        );
        match amc_core::atomic_write_string(&edl_path, &edl) {
            Ok(()) => {
                self.notice = Some(format!(
                    "Exported {} marker(s) → {}",
                    timeline_markers.len(),
                    edl_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("markers.edl")
                ));
            }
            Err(err) => {
                self.notice = Some(format!("Failed to export markers: {err}"));
            }
        }
        cx.notify();
    }

    /// Marks the opening clip as video or audio-only (playlist entries carry their own flag).
    pub fn with_has_video(mut self, has_video: bool) -> Self {
        self.has_video = has_video;
        self
    }

    fn take_screenshot(&mut self, cx: &mut Context<Self>) {
        if !self.has_video {
            self.notice = Some("Screenshot capture is unavailable for audio-only clips".into());
            cx.notify();
            return;
        }
        let Some(ffmpeg) = self.ffmpeg_path.clone() else {
            self.notice = Some("ffmpeg unavailable for frame capture.".into());
            cx.notify();
            return;
        };
        let input = self.path.clone();
        let ts = self.state.position.max(0.0);
        let dims = self.source_dimensions;
        let crop = self.crop.clone();
        let adjustments = self.adjustments.clone();
        let bit_depth = self.bit_depth;
        let has_alpha = self.has_alpha;
        let out_dir = self.output_dir.clone();
        let settings = self.screenshot_settings.clone();
        self.notice = Some("Capturing still frame…".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    capture_frame_screenshot(
                        &ffmpeg,
                        &input,
                        ts,
                        dims,
                        crop.as_ref(),
                        adjustments.as_ref(),
                        bit_depth,
                        has_alpha,
                        &settings,
                        &out_dir,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(saved) => {
                        let name = saved
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("still.png");
                        view.notice = Some(format!("Saved still: {name}"));
                    }
                    Err(e) => {
                        view.notice = Some(format!("Still capture failed: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_playlist(
        &mut self,
        items: Vec<FullscreenPlaylistItem>,
        current_index: usize,
        source_timecode: Option<String>,
        on_position_sync: Option<PositionSyncCallback>,
        cx: &mut Context<Self>,
    ) {
        self.playlist = items;
        self.playlist_index = current_index.min(self.playlist.len().saturating_sub(1));
        self.source_timecode = source_timecode;
        self.on_position_sync = on_position_sync;
        if let Some(entry) = self
            .playlist
            .get(self.playlist_index)
            .filter(|e| e.item_id == self.item_id)
        {
            self.loop_enabled = entry.loop_playback;
            self.apply_playback_loop();
        }
        cx.notify();
    }

    fn step_playlist(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.playlist.len() <= 1 {
            return;
        }
        let len = self.playlist.len() as isize;
        let next_raw = self.playlist_index as isize + delta;
        let next_idx = if next_raw < 0 {
            if self.loop_queue {
                (len - 1) as usize
            } else {
                return;
            }
        } else if next_raw >= len {
            if self.loop_queue {
                0
            } else {
                return;
            }
        } else {
            next_raw as usize
        };
        if next_idx == self.playlist_index {
            return;
        }
        // Sync outgoing clip's playback position and trim back before switching
        if let Some(cb) = &self.on_position_sync {
            cb(self.item_id, self.state.position.max(0.0));
        }
        if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.seek = None;
        }
        if let Some(slot) = self.playlist.get_mut(self.playlist_index) {
            slot.trim = self.trim.clone();
            slot.loop_playback = self.loop_enabled;
        }
        let entry = self.playlist[next_idx].clone();
        self.playlist_index = next_idx;
        self.pending_playlist_load = true;
        self.state.file_loaded = false;
        self.item_id = entry.item_id;
        self.path = entry.path.clone();
        self.title = entry
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Player")
            .to_string();
        self.trim_fps = entry.fps.filter(|f| f.is_finite() && *f > 0.0);
        self.source_fps = self.trim_fps.unwrap_or(25.0);
        self.source_dimensions = entry.source_dimensions;
        self.source_timecode = entry.source_timecode;
        self.crop = entry.crop;
        self.adjustments = entry.adjustments.clone();
        self.trim = entry.trim.clone();
        self.loop_enabled = entry.loop_playback;
        self.audio_track_count = entry.audio_track_count;
        self.audio_track_labels = entry.audio_track_labels;
        self.audio_track_channels = entry.audio_track_channels;
        self.subtitle_track_count = entry.subtitle_track_count;
        self.subtitle_track_labels = entry.subtitle_track_labels;
        self.has_alpha = entry.has_alpha;
        self.has_video = entry.has_video;
        self.bit_depth = entry.bit_depth;
        self.open_track_menu = None;
        self.selected_audio_track = None;
        self.selected_subtitle_track = None;
        self.filmstrip = None;
        self.waveform = None;
        self.audio_meter = None;
        self.session_lufs = None;
        self.markers.clear();
        self.keyframes = KeyframeIndex::default();
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
        self.state.position = self.trim.start.unwrap_or(0.0);
        self.metadata_duration = entry
            .duration
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.0);
        self.state.duration = self.metadata_duration;

        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let _ = guard.load_file_at(&self.path, self.trim.start);
            let _ = guard.set_audio_track(None);
            let _ = guard.set_subtitle_track(None);
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                self.trim.start,
                self.trim.end,
                self.known_duration(),
            );
            let eff_adj = self.adjustments.clone().unwrap_or_default();
            guard.apply_media_adjustments(&eff_adj);
        }
        // Re-extract filmstrip, waveform, audio meter, and session LUFS for the newly loaded clip!
        self.spawn_clip_assets(cx);
        self.notice = Some(format!(
            "Clip {}/{}: {}",
            self.playlist_index + 1,
            self.playlist.len(),
            self.title
        ));
        cx.notify();
    }

    fn clear_trim_in(&mut self, cx: &mut Context<Self>) {
        self.trim.start = None;
        self.sync_trim(cx);
    }

    fn clear_trim_out(&mut self, cx: &mut Context<Self>) {
        self.trim.end = None;
        self.sync_trim(cx);
    }

    fn sync_trim(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                self.trim.start,
                self.trim.end,
                self.known_duration(),
            );
        }
        if let Some(cb) = &self.on_trim_changed {
            cb(self.item_id, self.trim.clone());
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wake_controls(cx);
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let alt = event.keystroke.modifiers.alt;
        let shift = event.keystroke.modifiers.shift;

        // Direct timecode jump input mode (Swift parity: type digits/+/-/:/;/., Enter to jump, Esc to cancel)
        if self.tc_jump_active {
            let norm = amc_core::normalize_key(&event.keystroke.key);
            match norm.as_str() {
                "escape" => {
                    self.tc_jump_active = false;
                    self.tc_jump_buffer.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    let query = self.tc_jump_buffer.trim().to_string();
                    self.tc_jump_active = false;
                    self.tc_jump_buffer.clear();
                    if !query.is_empty() {
                        if let Some(target) = parse_timecode_jump(
                            &query,
                            self.timecode_mode.setting(),
                            self.state.position,
                            self.state.duration.max(0.0),
                            self.source_fps,
                            self.source_timecode.as_deref(),
                        ) {
                            self.seek_absolute(target, cx);
                            self.notice = Some(format!("Jumped to {}", format_timecode(target, self.source_fps)));
                        } else {
                            self.notice = Some(format!("Invalid timecode: {query}"));
                            cx.notify();
                        }
                    } else {
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    self.tc_jump_buffer.pop();
                    if self.tc_jump_buffer.is_empty() {
                        self.tc_jump_active = false;
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    if let Some(ch) = event.keystroke.key_char.as_deref() {
                        let valid = ch.chars().all(|c| {
                            c.is_ascii_digit()
                                || matches!(c, ':' | ';' | '.' | '+' | '-' | 'f' | 'F')
                        });
                        if valid && !ch.is_empty() {
                            self.tc_jump_buffer.push_str(ch);
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                    }
                }
            }
            cx.stop_propagation();
            return;
        }

        let key = event.keystroke.key.as_str();
        let resolved = self
            .shortcuts
            .resolve(ShortcutScope::Fullscreen, key, primary, alt, shift);
        // Rust additions kept from earlier releases: Shift+←/→ step 10 frames and Shift+K snaps
        // the trim range to keyframes. They run before the bare-key fallback would claim them.
        if resolved.is_none() && shift && !primary && !alt {
            let nk = amc_core::normalize_key(key);
            let handled = match nk.as_str() {
                "left" => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    self.seek_absolute((self.state.position - step).max(0.0), cx);
                    true
                }
                "right" => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    let dur = self.state.duration.max(0.0);
                    self.seek_absolute((self.state.position + step).min(dur), cx);
                    true
                }
                "k" => {
                    self.snap_trim_to_keyframes(cx);
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                return;
            }
        }
        // Arrows, Space and J/K/L with modifiers that do nothing here run what the bare key runs
        // (Swift `FullscreenPlayerView` key monitor).
        let resolved = resolved.or_else(|| {
            self.shortcuts
                .resolve_bare_key_fallback(ShortcutScope::Fullscreen, key, primary, alt, shift)
        });
        if let Some(cmd) = resolved {
            match cmd {
                ShortcutCommand::FullscreenExit => window.remove_window(),
                ShortcutCommand::FullscreenPlayPause => self.toggle_pause(cx),
                ShortcutCommand::FullscreenStepBack => self.step_frame(false, cx),
                ShortcutCommand::FullscreenStepForward => self.step_frame(true, cx),
                ShortcutCommand::FullscreenStepBack10 => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    self.seek_absolute((self.state.position - step).max(0.0), cx);
                }
                ShortcutCommand::FullscreenStepForward10 => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    let dur = self.state.duration.max(0.0);
                    self.seek_absolute((self.state.position + step).min(dur), cx);
                }
                ShortcutCommand::FullscreenSetIn => self.set_trim_in(cx),
                ShortcutCommand::FullscreenSetOut => self.set_trim_out(cx),
                ShortcutCommand::FullscreenClearIn => self.clear_trim_in(cx),
                ShortcutCommand::FullscreenClearOut => self.clear_trim_out(cx),
                ShortcutCommand::FullscreenClearTrim => self.clear_trim(cx),
                ShortcutCommand::FullscreenJumpToIn => {
                    self.seek_absolute(self.trim.start.unwrap_or(0.0), cx);
                }
                ShortcutCommand::FullscreenJumpToOut => {
                    let target = self.trim.end.unwrap_or(self.state.duration);
                    self.seek_absolute(target, cx);
                }
                ShortcutCommand::FullscreenShuttleReverse => self.shuttle_jkl(-1, cx),
                // K toggles play/pause like Swift's player (pauses a shuttle, resumes at 1×).
                ShortcutCommand::FullscreenShuttlePause => {
                    self.shuttle_jkl(if self.state.paused { 1 } else { 0 }, cx)
                }
                ShortcutCommand::FullscreenShuttleForward => self.shuttle_jkl(1, cx),
                ShortcutCommand::FullscreenSlowReverse => self.set_slow_shuttle(true, cx),
                ShortcutCommand::FullscreenSlowForward => self.set_slow_shuttle(false, cx),
                ShortcutCommand::FullscreenToggleLoop => self.toggle_loop(cx),
                ShortcutCommand::FullscreenCycleTimecode => {
                    self.timecode_mode = self.timecode_mode.next();
                    cx.notify();
                }
                ShortcutCommand::FullscreenJumpTimecode => {
                    self.tc_jump_active = true;
                    self.tc_jump_buffer.clear();
                    cx.notify();
                }
                ShortcutCommand::FullscreenToggleHud => {
                    self.show_hud = !self.show_hud;
                    cx.notify();
                }
                ShortcutCommand::FullscreenAddMarker => {
                    let pos = self.state.position.max(0.0);
                    let label = format!("M{}", self.markers.len() + 1);
                    self.markers.push((pos, label.clone()));
                    self.markers
                        .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                    self.notice = Some(format!(
                        "Added marker {label} at {}",
                        format_timecode(pos, self.source_fps)
                    ));
                    cx.notify();
                }
                ShortcutCommand::FullscreenToggleMute => self.toggle_mute(cx),
                ShortcutCommand::FullscreenVolumeUp => self.adjust_volume(10.0, cx),
                ShortcutCommand::FullscreenVolumeDown => self.adjust_volume(-10.0, cx),
                ShortcutCommand::FullscreenScreenshot => self.take_screenshot(cx),
                ShortcutCommand::FullscreenPrevItem => self.step_playlist(-1, cx),
                ShortcutCommand::FullscreenNextItem => self.step_playlist(1, cx),
                ShortcutCommand::FullscreenToggleAutoNext => {
                    self.auto_next = !self.auto_next;
                    self.notice = Some(if self.auto_next {
                        "Auto-Next: On".into()
                    } else {
                        "Auto-Next: Off".into()
                    });
                    self.sync_trim(cx);
                }
                ShortcutCommand::FullscreenToggleLoopQueue => {
                    if !self.auto_next {
                        let key = self
                            .shortcuts
                            .binding_for(ShortcutCommand::FullscreenToggleAutoNext)
                            .display_label();
                        self.notice = Some(format!("Enable Auto-Next [{key}] to Loop Queue"));
                    } else {
                        self.loop_queue = !self.loop_queue;
                        self.notice = Some(if self.loop_queue {
                            "Loop Queue: On".into()
                        } else {
                            "Loop Queue: Off".into()
                        });
                    }
                    cx.notify();
                }
                ShortcutCommand::FullscreenToggleAudioMeter => {
                    self.show_audio_meter = !self.show_audio_meter;
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        if !primary
            && !alt
            && let Some(ch) = event.keystroke.key_char.as_deref()
            && ch.len() == 1
            && let Some(c) = ch.chars().next()
            && (c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ':' | ';'))
        {
            self.tc_jump_active = true;
            self.tc_jump_buffer.clear();
            self.tc_jump_buffer.push(c);
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if primary || alt {
            return;
        }
        let norm_key = amc_core::normalize_key(key);
        match norm_key.as_str() {
            "f" if !shift => {
                window.toggle_fullscreen();
            }
            "home" => self.seek_absolute(self.trim.start.unwrap_or(0.0), cx),
            "end" => {
                let target = self
                    .trim
                    .end
                    .unwrap_or_else(|| (self.state.duration - 0.1).max(0.0));
                self.seek_absolute(target, cx);
            }
            "[" => {
                if let Some(ts) = self.keyframes.previous_before(self.state.position) {
                    self.seek_absolute(ts, cx);
                }
            }
            "]" => {
                if let Some(ts) = self.keyframes.next_after(self.state.position) {
                    self.seek_absolute(ts, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn snap_trim_to_keyframes(&mut self, cx: &mut Context<Self>) {
        if !self.keyframes.is_empty() && (self.trim.start.is_some() || self.trim.end.is_some()) {
            let dur_opt = (self.state.duration > 0.0).then_some(self.state.duration);
            let snapped = self.keyframes.snap_trim_lossless(&self.trim, dur_opt);
            self.trim = snapped;
            self.sync_trim(cx);
            self.notice = Some("Snapped trim range to nearest keyframes.".into());
            cx.notify();
        }
    }
}

impl Render for FullscreenPlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let theme_muted = theme.muted_foreground;
        let dur = self.state.duration.max(0.0);
        let playhead_frac = if dur > 0.0 {
            (self.state.position / dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let in_frac = if dur > 0.0 {
            (self.trim.start.unwrap_or(0.0) / dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let out_frac = if dur > 0.0 {
            (self.trim.end.unwrap_or(dur) / dur).clamp(in_frac as f64, 1.0) as f32
        } else {
            1.0
        };
        let has_trim = self.trim.start.is_some() || self.trim.end.is_some();
        let tc = self.timecode_mode.format_position_with_source(
            self.state.position,
            self.source_fps,
            self.source_timecode.as_deref(),
        );
        let dur_tc = match self.timecode_mode {
            TimecodeDisplayMode::Frames => {
                format!("{} f", (dur.max(0.0) * self.source_fps.max(1.0)).round() as u64)
            }
            _ => format_timecode(dur, self.source_fps),
        };
        let play_label = if self.state.paused { "Play" } else { "Pause" };
        let speed_badge = if !self.state.paused
            && (self.state.reverse || (self.state.speed - 1.0).abs() > 0.05)
        {
            Some(if self.state.reverse {
                format!("◀ {:.1}x", self.state.speed)
            } else {
                format!("{:.1}x ▶", self.state.speed)
            })
        } else {
            None
        };

        let bounds_paint = self.timeline_bounds.clone();
        let bounds_click = self.timeline_bounds.clone();
        let vol_bounds_paint = self.volume_slider_bounds.clone();
        let vol_bounds_click = self.volume_slider_bounds.clone();
        let bars_shown = !self.cursor_hide_zone_active
            && (self.controls_visible || self.controls_pinned || self.state.paused);
        let live_meter = if self.show_audio_meter {
            self.audio_meter.as_ref().map(|meter| {
                let sample = if !self.state.paused {
                    meter.sample_at(self.state.position).unwrap_or_default()
                } else {
                    AudioMeterSample::default()
                };
                render_audio_meter(
                    sample,
                    meter.channel_count(),
                    &self.peak_hold_db,
                    theme.mono_font_family.clone(),
                    rgba(0xffffff18).into(),
                    theme.muted_foreground,
                )
            })
        } else {
            None
        };

        let is_native_metal = self.native_metal;
        div()
            .size_full()
            .when(!is_native_metal, |el| el.bg(design::surface::PLAYER_STAGE))
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                this.wake_controls(cx);
            }))
            .relative()
            // Full-bleed Video Canvas (never reflows when floating HUD bars auto-hide)
            .child(
                div()
                    .id("fs-video-canvas")
                    .size_full()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!is_native_metal, |el| el.bg(rgb(0x050608)))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            if ev.click_count >= 2 {
                                window.remove_window();
                            } else {
                                this.toggle_pause(cx);
                            }
                        }),
                    )
                    // Bounds recorder for exact picture-rect alignment & native CAMetalLayer sizing
                    .child({
                        let canvas_bounds_ref = self.canvas_bounds.clone();
                        #[cfg(target_os = "macos")]
                        let metal_host_paint = self.native_metal.then(|| self.metal_host.clone()).flatten();
                        #[cfg(target_os = "macos")]
                        let player_paint = self.player.clone();
                        #[cfg(target_os = "macos")]
                        let pending_scrub_paint = self.pending_scrub.clone();
                        #[cfg(target_os = "macos")]
                        let hide_metal = self.init_error.is_some() || !self.has_video;
                        canvas(
                            move |bounds, window, _| {
                                canvas_bounds_ref.set(bounds);
                                #[cfg(target_os = "macos")]
                                if let Some(host) = &metal_host_paint
                                    && let Some((dw, dh)) =
                                        host.sync_bounds(bounds, window.scale_factor(), hide_metal)
                                {
                                    if let Some(player) = &player_paint
                                        && let Ok(guard) = player.try_lock()
                                    {
                                        guard.set_native_surface_size(dw, dh);
                                    } else if let Ok(mut pending) = pending_scrub_paint.lock() {
                                        pending.surface_size = Some((dw, dh));
                                    }
                                }
                                #[cfg(not(target_os = "macos"))]
                                let _ = window;
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                    })
                    .when(self.has_alpha && self.has_video && self.current_frame.is_some(), |el| {
                        if let Some((pl, pt, pw, ph)) = self.picture_rect_in_canvas() {
                            el.child(
                                img(alpha_checkerboard_image())
                                    .absolute()
                                    .left(px(pl))
                                    .top(px(pt))
                                    .w(px(pw))
                                    .h(px(ph))
                                    .object_fit(ObjectFit::Cover),
                            )
                        } else {
                            el.child(
                                img(alpha_checkerboard_image())
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                        }
                    })
                    .when_some(self.current_frame.clone().filter(|_| self.has_video), |el, frame| {
                        el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    })
                    // Audio-only clips play over a black viewport (Swift `videoContent`).
                    .when(!self.has_video, |el| {
                        el.child(div().absolute().inset_0().bg(rgb(0x000000)))
                    })
                    // Active crop bounding-box preview overlay aligned to exact video picture rect
                    .when_some(
                        self.crop.clone().filter(|c| self.has_video && !c.is_full_frame()),
                        |el, c| {
                        let x64 = c.x.clamp(0.0, 0.99);
                        let y64 = c.y.clamp(0.0, 0.99);
                        let max_w = (1.0 - x64).max(0.0);
                        let max_h = (1.0 - y64).max(0.0);
                        let x = x64 as f32;
                        let y = y64 as f32;
                        let w = c.width.clamp(0.01_f64.min(max_w), max_w) as f32;
                        let h = c.height.clamp(0.01_f64.min(max_h), max_h) as f32;
                        if let Some((pl, pt, pw, ph)) = self.picture_rect_in_canvas() {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(pl + x * pw))
                                    .top(px(pt + y * ph))
                                    .w(px(w * pw))
                                    .h(px(h * ph))
                                    .border_2()
                                    .border_color(rgb(0x38bdf8))
                                    .rounded(px(2.0)),
                            )
                        } else {
                            el.child(
                                div()
                                    .absolute()
                                    .left(relative(x))
                                    .top(relative(y))
                                    .w(relative(w))
                                    .h(relative(h))
                                    .border_2()
                                    .border_color(rgb(0x38bdf8))
                                    .rounded(px(2.0)),
                            )
                        }
                    },
                    )
                    .when(
                        self.init_error.is_some()
                            || (!self.native_metal && self.has_video && self.current_frame.is_none()),
                        |el| {
                        if let Some(err) = self.init_error.clone() {
                            el.child(
                                div()
                                    .p_5()
                                    .max_w(px(460.0))
                                    .rounded(design::radius::LG)
                                    .bg(design::surface::POPOVER)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DANGER)
                                    .shadow(design::shadow::modal())
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xfca5a5))
                                            .child("Playback Error"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(err),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap_2()
                                            .child(
                                                Button::new("fs-err-retry")
                                                    .primary()
                                                    .xsmall()
                                                    .label("Retry")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.retry_playback(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("fs-err-close")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Close")
                                                    .on_click(cx.listener(|_, _, window, _| {
                                                        window.remove_window();
                                                    })),
                                            ),
                                    ),
                            )
                        } else {
                            el.child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("Decoding video…"),
                            )
                        }
                    })
                    // Large SMPTE Timecode HUD overlay
                    .when(self.show_hud, |el| {
                        let fs_lufs = self.session_lufs.as_ref().and_then(|tl| {
                            let idx = ((self.state.position.max(0.0) * 10.0).floor() as usize)
                                .min(tl.len().saturating_sub(1));
                            tl.get(idx).map(|snap| {
                                let fmt_v = |v: Option<f64>| {
                                    v.map(|x| format!("{x:.1}"))
                                        .unwrap_or_else(|| "-∞".to_string())
                                };
                                format!(
                                    "Session LUFS · M {} · S {} · I {}",
                                    fmt_v(snap.momentary_lufs),
                                    fmt_v(snap.short_term_lufs),
                                    fmt_v(snap.integrated_lufs)
                                )
                            })
                        });
                        el.child(
                            div()
                                .id("fs-hud-timecode")
                                .absolute()
                                .top(if bars_shown { px(52.0) } else { px(16.0) })
                                .right_4()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::surface::MEDIA_OVERLAY)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .hover(|s| s.border_color(design::ring::SELECTED))
                                .cursor_pointer()
                                .shadow(design::shadow::popover())
                                .flex()
                                .flex_col()
                                .items_end()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.timecode_mode = this.timecode_mode.next();
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .text_2xl()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(rgb(0xf8fafc))
                                        .child(tc.clone()),
                                )
                                .when_some(fs_lufs, |hud, lufs_text| {
                                    hud.child(
                                        div()
                                            .text_xs()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_color(rgb(0x38bdf8))
                                            .child(lufs_text),
                                    )
                                })
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{} / {}  (Dur {dur_tc})",
                                            format_duration(self.state.position),
                                            format_duration(dur)
                                        )),
                                ),
                        )
                    })
                    // Floating timecode jump prompt overlay (Swift parity)
                    .when(self.tc_jump_active, |el| {
                        let buf_display = if self.tc_jump_buffer.is_empty() {
                            "Type timecode, ±sec, or f<frame>…".to_string()
                        } else {
                            self.tc_jump_buffer.clone()
                        };
                        el.child(
                            div()
                                .absolute()
                                .top(if bars_shown { px(52.0) } else { px(16.0) })
                                .left_1_2()
                                .px_4()
                                .py_2()
                                .rounded(design::radius::MD)
                                .bg(design::surface::MEDIA_OVERLAY)
                                .border_2()
                                .border_color(rgb(0x38bdf8))
                                .shadow(design::shadow::popover())
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0x38bdf8))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("JUMP TO:"),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(rgb(0xf8fafc))
                                        .child(buf_display),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("[Enter / Esc]"),
                                ),
                        )
                    })
                    // Floating JKL speed badge stays visible even when HUD is hidden (Swift parity)
                    .when_some(speed_badge, |el, badge| {
                        el.child(
                            div()
                                .absolute()
                                .top(if bars_shown { px(52.0) } else { px(16.0) })
                                .left_4()
                                .px_3()
                                .py_1()
                                .rounded(px(6.0))
                                .bg(rgba(0xf59e0bdd))
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0x111216))
                                .child(badge),
                        )
                    })
                    // Trailing-edge 60px Cursor-Hide Zone (Swift FullscreenCursorHideZone parity)
                    .child(
                        div()
                            .id("fs-cursor-hide-zone")
                            .absolute()
                            .top_12()
                            .bottom_12()
                            .right_0()
                            .w(px(60.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(bars_shown && !self.controls_pinned, |el| {
                                el.rounded_l(design::radius::MD)
                                    .border_l(design::HAIRLINE)
                                    .border_t(design::HAIRLINE)
                                    .border_b(design::HAIRLINE)
                                    .border_color(rgba(0xffffff22))
                                    .bg(rgba(0x00000028))
                                    .child(
                                        div()
                                            .px_1()
                                            .text_center()
                                            .text_xs()
                                            .text_color(rgba(0xffffff55))
                                            .child("Hide\nHUD"),
                                    )
                            })
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if this.cursor_hide_zone_active != *hovered {
                                    this.cursor_hide_zone_active = *hovered;
                                    if !*hovered {
                                        this.controls_visible = true;
                                        this.last_activity_at = Instant::now();
                                    }
                                    cx.notify();
                                }
                            })),
                    ),
            )
            // Floating Top Studio Title Bar overlay (auto-hides without resizing video canvas)
            .when(bars_shown, |root| root.child(
                div()
                    .id("fs-top-bar")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .px_5()
                    .py_2()
                    .bg(rgba(0x131316d9))
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.controls_hovered = *hovered;
                        if *hovered {
                            this.last_activity_at = Instant::now();
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{:.2} fps", self.source_fps)),
                            )
                            .when(self.playlist.len() > 1, |el| {
                                let idx_label =
                                    format!("{}/{}", self.playlist_index + 1, self.playlist.len());
                                let auto_btn = Button::new("fs-auto-next")
                                    .xsmall()
                                    .label("Auto-Next [A]");
                                let auto_btn = if self.auto_next {
                                    auto_btn.primary()
                                } else {
                                    auto_btn.ghost()
                                };
                                let loop_q_btn = Button::new("fs-loop-queue")
                                    .xsmall()
                                    .label("Loop Queue");
                                let loop_q_btn = if self.loop_queue {
                                    loop_q_btn.primary()
                                } else {
                                    loop_q_btn.ghost()
                                };
                                el.child(
                                    Button::new("fs-prev-clip")
                                        .ghost()
                                        .xsmall()
                                        .label("◀ Prev")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.step_playlist(-1, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(0x93c5fd))
                                        .child(idx_label),
                                )
                                .child(
                                    Button::new("fs-next-clip")
                                        .ghost()
                                        .xsmall()
                                        .label("Next ▶")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.step_playlist(1, cx);
                                        })),
                                )
                                .child(auto_btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.auto_next = !this.auto_next;
                                    if !this.auto_next {
                                        this.loop_queue = false;
                                    }
                                    this.sync_trim(cx);
                                })))
                                .when(self.auto_next, |row| {
                                    row.child(loop_q_btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.loop_queue = !this.loop_queue;
                                        cx.notify();
                                    })))
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(self.notice.clone(), |el, note| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(Hsla::from(rgb(0x38bdf8)))
                                        .child(note),
                                )
                            })
                            .when(!self.markers.is_empty(), |el| {
                                let count = self.markers.len();
                                el.child(
                                    Button::new("fs-export-markers")
                                        .outline()
                                        .xsmall()
                                        .label(format!("Export {count} Marker(s)"))
                                        .tooltip("Export timeline markers as a DaVinci Resolve EDL sidecar")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_markers_edl(cx);
                                        })),
                                )
                                .child(
                                    Button::new("fs-clear-markers")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear Markers")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.markers.clear();
                                            this.notice = Some("Cleared timeline markers.".into());
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("fs-snapshot")
                                    .outline()
                                    .xsmall()
                                    .label(format!(
                                        "Snapshot [{}]",
                                        self.shortcuts
                                            .binding_for(ShortcutCommand::FullscreenScreenshot)
                                            .display_label()
                                    ))
                                    .disabled(!self.has_video)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.take_screenshot(cx);
                                    })),
                            )
                            .child(
                                Button::new("fs-os-fullscreen")
                                    .ghost()
                                    .xsmall()
                                    .label(if window.is_fullscreen() {
                                        "Exit Fullscreen [F]"
                                    } else {
                                        "Fullscreen [F]"
                                    })
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.toggle_fullscreen();
                                    })),
                            )
                            .child(
                                Button::new("fs-hud-toggle")
                                    .ghost()
                                    .xsmall()
                                    .label(if self.show_hud {
                                        "Hide HUD [H]"
                                    } else {
                                        "Show HUD [H]"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_hud = !this.show_hud;
                                        cx.notify();
                                    })),
                            )
                            .child({
                                let pin = Button::new("fs-pin-controls")
                                    .xsmall()
                                    .label(if self.controls_pinned { "Pinned" } else { "Auto-Hide" })
                                    .tooltip("Keep control bars visible during playback or auto-hide after 3s");
                                let pin = if self.controls_pinned { pin.primary() } else { pin.ghost() };
                                pin.on_click(cx.listener(|this, _, _, cx| {
                                    this.controls_pinned = !this.controls_pinned;
                                    this.controls_visible = true;
                                    this.last_activity_at = Instant::now();
                                    cx.notify();
                                }))
                            })
                            .child(
                                Button::new("fs-close")
                                    .outline()
                                    .xsmall()
                                    .label("Close [Esc]")
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    })),
                            ),
                    ),
            ))
            // Floating Bottom Transport + Waveform/Filmstrip Timeline Deck overlay
            .when(bars_shown, |root| root.child(
                div()
                    .id("fs-bottom-bar")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .px_5()
                    .py_3()
                    .bg(rgba(0x131316e6))
                    .border_t(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_top())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.controls_hovered = *hovered;
                        if *hovered {
                            this.last_activity_at = Instant::now();
                        }
                        cx.notify();
                    }))
                    .when_some(live_meter, |el, meter| el.child(meter))
                    // Scrubbing timeline
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(56.0))
                            .rounded(design::radius::MD)
                            .overflow_hidden()
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::SUBTLE)
                            .shadow(design::shadow::well_inset())
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let bounds_cell = bounds_click.clone();
                                    move |this, ev: &MouseDownEvent, window, cx| {
                                        this.focus_handle.focus(window, cx);
                                        let bounds = bounds_cell.get();
                                        let w = f32::from(bounds.size.width).max(1.0);
                                        let rel_x = (f32::from(ev.position.x)
                                            - f32::from(bounds.origin.x))
                                        .clamp(0.0, w);
                                        let frac = (rel_x / w) as f64;
                                        let dur = this.state.duration.max(0.0);
                                        let anchor = frac * dur;
                                        if dur > 0.0
                                            && (ev.modifiers.control || ev.modifiers.platform)
                                        {
                                            this.precision_scrub_anchor = None;
                                            this.timeline_drag = TimelineDragMode::PaintRange {
                                                anchor_secs: this.trim_editor().snap(anchor),
                                            };
                                            this.update_timeline_drag(frac, cx);
                                        } else if dur > 0.0
                                            && ev.modifiers.shift
                                            && (this.trim.start.is_some()
                                                || this.trim.end.is_some())
                                        {
                                            let orig_start = this.trim.start.unwrap_or(0.0);
                                            let orig_end = this.trim.end.unwrap_or(dur);
                                            this.precision_scrub_anchor = None;
                                            if anchor >= orig_start && anchor <= orig_end {
                                                this.timeline_drag =
                                                    TimelineDragMode::SlideWindow {
                                                        anchor_secs: anchor,
                                                        orig_start,
                                                        orig_end,
                                                    };
                                            } else {
                                                this.timeline_drag = TimelineDragMode::Scrub;
                                            }
                                            this.update_timeline_drag(frac, cx);
                                        } else {
                                            this.timeline_drag = TimelineDragMode::Scrub;
                                            if ev.modifiers.alt {
                                                this.precision_scrub_anchor =
                                                    Some((frac, this.state.position.max(0.0)));
                                            } else {
                                                this.precision_scrub_anchor = None;
                                                this.update_timeline_drag(frac, cx);
                                            }
                                        }
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                if this.timeline_drag == TimelineDragMode::None {
                                    return;
                                }
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    this.finish_timeline_drag(cx);
                                    return;
                                }
                                let bounds = bounds_click.get();
                                let w = f32::from(bounds.size.width).max(1.0);
                                let rel_x = (f32::from(ev.position.x) - f32::from(bounds.origin.x))
                                    .clamp(0.0, w);
                                let frac = (rel_x / w) as f64;
                                if ev.modifiers.alt && this.timeline_drag == TimelineDragMode::Scrub {
                                    let dur = this.state.duration.max(0.0);
                                    if dur > 0.0 {
                                        let (anchor_frac, anchor_time) = *this
                                            .precision_scrub_anchor
                                            .get_or_insert((frac, this.state.position.max(0.0)));
                                        let delta_secs = (frac - anchor_frac) * dur * 0.1;
                                        let target = (anchor_time + delta_secs).clamp(0.0, dur);
                                        this.seek_absolute(target, cx);
                                        return;
                                    }
                                } else {
                                    this.precision_scrub_anchor = None;
                                }
                                this.update_timeline_drag(frac, cx);
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.finish_timeline_drag(cx);
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.finish_timeline_drag(cx);
                                }),
                            )
                            .when_some(self.filmstrip.clone(), |el, strip| {
                                el.child(img(strip).size_full().object_fit(ObjectFit::Fill))
                            })
                            .when_some(self.waveform.clone(), |el, wave| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .opacity(0.65)
                                        .child(img(wave).size_full().object_fit(ObjectFit::Fill)),
                                )
                            })
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        bounds_paint.set(bounds);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            // Dimmed out-of-trim regions
                            .when(in_frac > 0.001, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .w(relative(in_frac))
                                        .bg(rgba(0x000000aa)),
                                )
                            })
                            .when(out_frac < 0.999, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(out_frac))
                                        .right_0()
                                        .bg(rgba(0x000000aa)),
                                )
                            })
                            // Active trim border + draggable In/Out handles
                            .when(has_trim, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(relative(in_frac))
                                        .top_0()
                                        .bottom_0()
                                        .w(relative((out_frac - in_frac).max(0.005)))
                                        .border_t_2()
                                        .border_b_2()
                                        .border_color(rgb(0xf59e0b)),
                                )
                            })
                            .when(dur > 0.0, |el| {
                                let active_in = self.timeline_drag == TimelineDragMode::TrimIn
                                    || self.trim.start.is_some();
                                let active_out = self.timeline_drag == TimelineDragMode::TrimOut
                                    || self.trim.end.is_some();
                                let right_offset = (1.0 - out_frac).clamp(0.0, 0.97);
                                el.child(
                                    div()
                                        .id("fs-trim-in-handle")
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(in_frac.min(0.97)))
                                        .w(px(11.0))
                                        .rounded_l(px(3.0))
                                        .bg(if active_in {
                                            rgba(0xf59e0bee)
                                        } else {
                                            rgba(0xf59e0b66)
                                        })
                                        .hover(|s| s.bg(rgb(0xfbbf24)))
                                        .cursor_col_resize()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                                this.focus_handle.focus(window, cx);
                                                cx.stop_propagation();
                                                if ev.modifiers.alt {
                                                    let dur = this.state.duration.max(0.0);
                                                    this.timeline_drag =
                                                        TimelineDragMode::SymmetricTrim {
                                                            orig_start: this
                                                                .trim
                                                                .start
                                                                .unwrap_or(0.0),
                                                            orig_end: this.trim.end.unwrap_or(dur),
                                                            from_start: true,
                                                        };
                                                } else {
                                                    this.timeline_drag = TimelineDragMode::TrimIn;
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            div()
                                                .w(px(2.0))
                                                .h(px(18.0))
                                                .rounded(px(1.0))
                                                .bg(rgb(0x111216)),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("fs-trim-out-handle")
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right(relative(right_offset))
                                        .w(px(11.0))
                                        .rounded_r(px(3.0))
                                        .bg(if active_out {
                                            rgba(0xf59e0bee)
                                        } else {
                                            rgba(0xf59e0b66)
                                        })
                                        .hover(|s| s.bg(rgb(0xfbbf24)))
                                        .cursor_col_resize()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                                this.focus_handle.focus(window, cx);
                                                cx.stop_propagation();
                                                if ev.modifiers.alt {
                                                    let dur = this.state.duration.max(0.0);
                                                    this.timeline_drag =
                                                        TimelineDragMode::SymmetricTrim {
                                                            orig_start: this
                                                                .trim
                                                                .start
                                                                .unwrap_or(0.0),
                                                            orig_end: this.trim.end.unwrap_or(dur),
                                                            from_start: false,
                                                        };
                                                } else {
                                                    this.timeline_drag = TimelineDragMode::TrimOut;
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            div()
                                                .w(px(2.0))
                                                .h(px(18.0))
                                                .rounded(px(1.0))
                                                .bg(rgb(0x111216)),
                                        ),
                                )
                            })
                            // Keyframe ticks along bottom edge of timeline
                            .when(dur > 0.0 && !self.keyframes.is_empty(), |el| {
                                let step = (self.keyframes.timestamps.len() / 160).max(1);
                                el.children(
                                    self.keyframes
                                        .timestamps
                                        .iter()
                                        .step_by(step)
                                        .copied()
                                        .map(|ts| {
                                            let frac = (ts / dur).clamp(0.0, 1.0) as f32;
                                            div()
                                                .absolute()
                                                .bottom_0()
                                                .left(relative(frac))
                                                .w(px(1.5))
                                                .h(px(6.0))
                                                .bg(rgba(0xfbbf24aa))
                                        }),
                                )
                            })
                            // Placed timeline markers (Shift+M)
                            .when(dur > 0.0 && !self.markers.is_empty(), |el| {
                                el.children(self.markers.iter().enumerate().map(|(mi, (ts, lbl))| {
                                    let frac = (*ts / dur).clamp(0.0, 1.0) as f32;
                                    let target_ts = *ts;
                                    div()
                                        .id(SharedString::from(format!("fs-marker-{mi}")))
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(frac))
                                        .w(px(2.0))
                                        .bg(rgb(0x22d3ee))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.seek_absolute(target_ts, cx);
                                            }),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(2.0))
                                                .left(px(3.0))
                                                .px_1()
                                                .rounded(px(2.0))
                                                .bg(rgba(0x0891b2dd))
                                                .text_size(px(9.0))
                                                .text_color(rgb(0xf8fafc))
                                                .child(lbl.clone()),
                                        )
                                }))
                            })
                            // Playhead
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(playhead_frac.min(0.996)))
                                    .w(px(2.0))
                                    .bg(rgb(0xef4444)),
                            ),
                    )
                    // Transport + Trim controls
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("fs-skip-back")
                                            .ghost()
                                            .small()
                                            .label("−10s")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.seek_absolute(
                                                    (this.state.position - 10.0).max(0.0),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-j")
                                            .ghost()
                                            .small()
                                            .label("J ◀◀")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shuttle_jkl(-1, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-prev-f")
                                            .ghost()
                                            .small()
                                            .label("-1f")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_frame(false, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-play")
                                            .primary()
                                            .small()
                                            .label(play_label)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_pause(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-next-f")
                                            .ghost()
                                            .small()
                                            .label("+1f")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step_frame(true, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-l")
                                            .ghost()
                                            .small()
                                            .label("▶▶ L")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shuttle_jkl(1, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-skip-fwd")
                                            .ghost()
                                            .small()
                                            .label("+10s")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let dur = this.state.duration.max(0.0);
                                                this.seek_absolute(
                                                    (this.state.position + 10.0).min(dur),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-mute")
                                            .ghost()
                                            .small()
                                            .label(if self.muted {
                                                "🔇 Muted".to_string()
                                            } else {
                                                format!("🔊 {:.0}%", self.volume_pct)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_mute(cx);
                                            })),
                                    )
                                    .child({
                                        let vol_frac = if self.muted {
                                            0.0_f32
                                        } else {
                                            (self.volume_pct / 150.0).clamp(0.0, 1.0) as f32
                                        };
                                        let vb_click = vol_bounds_click.clone();
                                        let vb_move = vol_bounds_click.clone();
                                        div()
                                            .id("fs-vol-slider")
                                            .relative()
                                            .w(px(76.0))
                                            .h(px(18.0))
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .tooltip(design::tooltip("Drag to set volume (0–150%)"))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    this.volume_dragging = true;
                                                    let b = vb_click.get();
                                                    let w = f32::from(b.size.width).max(1.0);
                                                    let rel = ((f32::from(ev.position.x) - f32::from(b.origin.x)) / w)
                                                        .clamp(0.0, 1.0) as f64;
                                                    this.set_volume_pct(rel * 150.0, cx);
                                                }),
                                            )
                                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                                if !this.volume_dragging {
                                                    return;
                                                }
                                                if ev.pressed_button != Some(MouseButton::Left) {
                                                    this.volume_dragging = false;
                                                    return;
                                                }
                                                let b = vb_move.get();
                                                let w = f32::from(b.size.width).max(1.0);
                                                let rel = ((f32::from(ev.position.x) - f32::from(b.origin.x)) / w)
                                                    .clamp(0.0, 1.0) as f64;
                                                this.set_volume_pct(rel * 150.0, cx);
                                            }))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, _| {
                                                    this.volume_dragging = false;
                                                }),
                                            )
                                            .on_mouse_up_out(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, _| {
                                                    this.volume_dragging = false;
                                                }),
                                            )
                                            .child(
                                                canvas(
                                                    move |bounds, _, _| {
                                                        vol_bounds_paint.set(bounds);
                                                    },
                                                    |_, _, _, _| {},
                                                )
                                                .absolute()
                                                .inset_0(),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(4.0))
                                                    .rounded_full()
                                                    .bg(rgba(0xffffff28))
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(relative(vol_frac))
                                                            .bg(if self.volume_pct > 100.0 {
                                                                rgb(0xf59e0b)
                                                            } else {
                                                                rgb(0x38bdf8)
                                                            }),
                                                    ),
                                            )
                                    })
                                    .when(self.audio_track_count > 1, |el| {
                                        let lbl = match self.selected_audio_track {
                                            None => format!("A:Auto ({})", self.audio_track_count),
                                            Some(n) => format!("A:{n}/{}", self.audio_track_count),
                                        };
                                        let open = self.open_track_menu == Some(FullscreenTrackMenu::Audio);
                                        let b = Button::new("fs-audio-track").small().label(lbl);
                                        let b = if open { b.primary() } else { b.ghost() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_track_menu = if this.open_track_menu == Some(FullscreenTrackMenu::Audio) {
                                                None
                                            } else {
                                                Some(FullscreenTrackMenu::Audio)
                                            };
                                            cx.notify();
                                        })))
                                    })
                                    .when(self.subtitle_track_count > 0, |el| {
                                        let lbl = match self.selected_subtitle_track {
                                            None => "Sub:Off".to_string(),
                                            Some(n) => format!("Sub:{n}/{}", self.subtitle_track_count),
                                        };
                                        let open = self.open_track_menu == Some(FullscreenTrackMenu::Subtitle);
                                        let b = Button::new("fs-sub-track").small().label(lbl);
                                        let b = if open { b.primary() } else { b.ghost() };
                                        el.child(b.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_track_menu = if this.open_track_menu == Some(FullscreenTrackMenu::Subtitle) {
                                                None
                                            } else {
                                                Some(FullscreenTrackMenu::Subtitle)
                                            };
                                            cx.notify();
                                        })))
                                    })
                                    .child({
                                        let btn = Button::new("fs-loop").small().label(
                                            if self.loop_enabled {
                                                "Loop: On"
                                            } else {
                                                "Loop: Off"
                                            },
                                        );
                                        let btn = if self.loop_enabled {
                                            btn.primary()
                                        } else {
                                            btn.ghost()
                                        };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_loop(cx);
                                        }))
                                    })
                                    .when(self.audio_meter.is_some(), |el| {
                                        let btn = Button::new("fs-meter").small().label("Meter");
                                        let btn = if self.show_audio_meter {
                                            btn.outline()
                                        } else {
                                            btn.ghost()
                                        };
                                        el.child(btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.show_audio_meter = !this.show_audio_meter;
                                            cx.notify();
                                        })))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("fs-in")
                                            .outline()
                                            .small()
                                            .label("Set In [I]")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_trim_in(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("fs-out")
                                            .outline()
                                            .small()
                                            .label("Set Out [O]")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_trim_out(cx);
                                            })),
                                    )
                                    .when(has_trim, |el| {
                                        el.child(
                                            Button::new("fs-clear-trim")
                                                .ghost()
                                                .small()
                                                .label("Clear Trim")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.clear_trim(cx);
                                                })),
                                        )
                                    }),
                            ),
                    ),
            ))
            // Floating Named Track Picker Popover (Audio or Subtitles)
            .when_some(self.open_track_menu, |root, menu| {
                let is_audio = menu == FullscreenTrackMenu::Audio;
                let count = if is_audio {
                    self.audio_track_count
                } else {
                    self.subtitle_track_count
                };
                let labels = if is_audio {
                    self.audio_track_labels.clone()
                } else {
                    self.subtitle_track_labels.clone()
                };
                let active_sel = if is_audio {
                    self.selected_audio_track
                } else {
                    self.selected_subtitle_track
                };
                root.child(
                    div()
                        .id("fs-track-popover")
                        .absolute()
                        .bottom(px(136.0))
                        .left(px(280.0))
                        .occlude()
                        .min_w(px(230.0))
                        .max_w(px(360.0))
                        .p_2()
                        .rounded(design::radius::MD)
                        .bg(design::surface::PLAYER_BAR)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::STRONG)
                        .shadow(design::shadow::popover())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme_muted)
                                        .child(if is_audio {
                                            "Audio Track"
                                        } else {
                                            "Subtitle Track"
                                        }),
                                )
                                .child(
                                    Button::new("fs-trk-close")
                                        .ghost()
                                        .xsmall()
                                        .label("✕")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_track_menu = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child({
                            let is_none = active_sel.is_none();
                            let b = Button::new("fs-trk-none")
                                .xsmall()
                                .label(if is_audio {
                                    if is_none { "✓ Auto (Default)" } else { "Auto (Default)" }
                                } else if is_none {
                                    "✓ Off"
                                } else {
                                    "Off"
                                });
                            let b = if is_none { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if is_audio {
                                    this.select_audio_track(None, cx);
                                } else {
                                    this.select_subtitle_track(None, cx);
                                }
                            }))
                        })
                        .children((1..=count).map(move |idx| {
                            let label = labels
                                .get(idx - 1)
                                .cloned()
                                .unwrap_or_else(|| format!("Track {idx}"));
                            let is_act = active_sel == Some(idx);
                            let text = if is_act {
                                format!("✓ {label}")
                            } else {
                                label
                            };
                            let b = Button::new(SharedString::from(format!("fs-trk-{idx}")))
                                .xsmall()
                                .label(text);
                            let b = if is_act { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                if is_audio {
                                    this.select_audio_track(Some(idx), cx);
                                } else {
                                    this.select_subtitle_track(Some(idx), cx);
                                }
                            }))
                        })),
                )
            })
    }
}

impl Drop for FullscreenPlayerView {
    fn drop(&mut self) {
        if let Some(cb) = &self.on_position_sync {
            cb(self.item_id, self.state.position.max(0.0));
        }
        self._poll_task = None;
        if let Some(player) = self.player.take() {
            crate::player_core::dispose_player_async(player);
        }
        #[cfg(target_os = "macos")]
        if let Some(host) = self.metal_host.take() {
            host.set_hidden(true);
        }
    }
}
