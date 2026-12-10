use crate::design;
use amc_core::{
    AudioMeterSample, AudioMeterTrack, AudioSpectrumTrack, CropAspectPreset, CropRect,
    KeyframeIndex, METER_FLOOR_DB, MediaAdjustments, PlaybackLoudnessSnapshot, QueueItemId,
    SPECTRUM_BANDS, ShortcutCommand, ShortcutMap, ShortcutScope, TrimPlan, db_to_meter_fraction,
    format_duration, format_timecode,
};
use amc_media::{
    MpvFrame, MpvPlayer, MpvState, extract_audio_meter_track_with_channels,
    extract_audio_spectrum_track, extract_filmstrip_png, extract_playback_lufs_timeline,
    extract_waveform_png, probe_keyframes,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimelineLayer {
    Both,
    Filmstrip,
    Waveform,
}

impl TimelineLayer {
    fn next(self) -> Self {
        match self {
            Self::Both => Self::Waveform,
            Self::Waveform => Self::Filmstrip,
            Self::Filmstrip => Self::Both,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Both => "Strip+Wave",
            Self::Waveform => "Wave",
            Self::Filmstrip => "Strip",
        }
    }
}

#[derive(Debug, Clone)]
pub enum MpvPreviewEvent {
    TrimChanged {
        item_id: QueueItemId,
        trim: TrimPlan,
    },
    CropChanged {
        item_id: QueueItemId,
        crop: Option<CropRect>,
    },
    OpenFullscreen {
        item_id: QueueItemId,
    },
    TakeScreenshot {
        item_id: QueueItemId,
        timestamp_secs: f64,
    },
}

/// Renders a compact broadcast stereo L/R dBFS VU meter with peak-hold ticks.
pub(crate) fn render_stereo_audio_meter(
    sample: AudioMeterSample,
    peak_hold_l_db: f32,
    peak_hold_r_db: f32,
    mono_font: SharedString,
    _border: Hsla,
    muted: Hsla,
) -> AnyElement {
    let meter_bar = |label: &'static str, rms_db: f32, peak_db: f32, hold_db: f32| {
        let rms_frac = db_to_meter_fraction(rms_db);
        let peak_frac = db_to_meter_fraction(peak_db);
        let hold_frac = db_to_meter_fraction(hold_db);
        let fill_color = if peak_db >= -1.0 {
            rgb(0xef4444) // Clip / Red
        } else if peak_db >= -9.0 {
            rgb(0xf59e0b) // Hot / Amber
        } else {
            rgb(0x22c55e) // Safe / Green
        };
        let readout = if hold_db <= METER_FLOOR_DB + 0.5 {
            "-∞".to_string()
        } else {
            format!("{hold_db:+.1}")
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w(px(12.0))
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(muted)
                    .child(label),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(6.0))
                    .rounded(px(3.0))
                    .overflow_hidden()
                    .bg(design::surface::CANVAS)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .when(peak_frac > 0.005, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(relative(peak_frac))
                                .bg(fill_color)
                                .opacity(0.45),
                        )
                    })
                    .when(rms_frac > 0.005, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(relative(rms_frac))
                                .bg(fill_color),
                        )
                    })
                    .when(hold_frac > 0.01, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(relative(hold_frac.min(0.985)))
                                .top_0()
                                .bottom_0()
                                .w(px(2.0))
                                .bg(if hold_db >= -1.0 {
                                    rgb(0xf87171)
                                } else {
                                    rgb(0xf8fafc)
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .w(px(42.0))
                    .text_right()
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(if hold_db >= -1.0 {
                        Hsla::from(rgb(0xf87171))
                    } else {
                        muted
                    })
                    .child(readout),
            )
    };

    div()
        .w_full()
        .px_2()
        .py_1()
        .rounded(design::radius::SM)
        .bg(design::surface::WELL)
        .border(design::HAIRLINE)
        .border_color(design::ring::SUBTLE)
        .shadow(design::shadow::well_inset())
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(meter_bar(
            "L",
            sample.left_rms_db,
            sample.left_peak_db,
            peak_hold_l_db,
        ))
        .child(meter_bar(
            "R",
            sample.right_rms_db,
            sample.right_peak_db,
            peak_hold_r_db,
        ))
        .into_any_element()
}

/// Converts an RGBA8 `MpvFrame` into a GPUI `RenderImage` ready to paint via `img(...)`.
pub fn mpv_frame_to_render_image(mut frame: MpvFrame) -> Option<Arc<RenderImage>> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    for px in frame.rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // RGBA -> BGRA for GPUI RenderImage
    }
    let buf = RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(buf)])))
}

/// Converts PNG bytes into a GPUI `RenderImage`.
pub fn png_bytes_to_render_image(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory(png).ok()?.into_rgba8();
    for px in rgba.as_flat_samples_mut().samples.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // RGBA -> BGRA for GPUI RenderImage
    }
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(rgba)])))
}

pub struct MpvPreviewView {
    focus_handle: FocusHandle,
    player: Option<Arc<Mutex<MpvPlayer>>>,
    init_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    filmstrip: Option<Arc<RenderImage>>,
    waveform: Option<Arc<RenderImage>>,
    audio_meter: Option<AudioMeterTrack>,
    audio_spectrum: Option<AudioSpectrumTrack>,
    session_lufs: Option<Vec<PlaybackLoudnessSnapshot>>,
    show_spectrum: bool,
    show_session_lufs: bool,
    keyframes: KeyframeIndex,
    shortcuts: ShortcutMap,
    muted: bool,
    volume_pct: f64,
    audio_track_count: usize,
    selected_audio_track: Option<usize>,
    subtitle_track_count: usize,
    selected_subtitle_track: Option<usize>,
    is_scrubbing: bool,
    peak_hold_l_db: f32,
    peak_hold_r_db: f32,
    timeline_layer: TimelineLayer,
    state: MpvState,
    active_item_id: Option<QueueItemId>,
    loaded_file: Option<PathBuf>,
    source_fps: f64,
    source_dimensions: Option<(u32, u32)>,
    trim: TrimPlan,
    crop: Option<CropRect>,
    /// Tracks the latest painted bounds of the filmstrip timeline for accurate click-to-seek.
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    _poll_task: Option<Task<()>>,
}

impl EventEmitter<MpvPreviewEvent> for MpvPreviewView {}

impl MpvPreviewView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (player, init_error) = match MpvPlayer::new() {
            Ok(p) => (Some(Arc::new(Mutex::new(p))), None),
            Err(e) => (None, Some(e.to_string())),
        };

        let mut view = Self {
            focus_handle: cx.focus_handle(),
            player,
            init_error,
            current_frame: None,
            filmstrip: None,
            waveform: None,
            audio_meter: None,
            audio_spectrum: None,
            session_lufs: None,
            show_spectrum: false,
            show_session_lufs: false,
            keyframes: KeyframeIndex::default(),
            shortcuts: ShortcutMap::default(),
            muted: false,
            volume_pct: 100.0,
            audio_track_count: 0,
            selected_audio_track: None,
            subtitle_track_count: 0,
            selected_subtitle_track: None,
            is_scrubbing: false,
            peak_hold_l_db: METER_FLOOR_DB,
            peak_hold_r_db: METER_FLOOR_DB,
            timeline_layer: TimelineLayer::Both,
            state: MpvState::default(),
            active_item_id: None,
            loaded_file: None,
            source_fps: 25.0,
            source_dimensions: None,
            trim: TrimPlan::default(),
            crop: None,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            _poll_task: None,
        };

        if view.player.is_some() {
            view.start_render_loop(cx);
        }

        view
    }

    pub fn is_available(&self) -> bool {
        self.player.is_some()
    }

    pub fn set_shortcuts(&mut self, shortcuts: ShortcutMap) {
        self.shortcuts = shortcuts;
    }

    pub fn sync_adjustments(&self, adjustments: Option<&MediaAdjustments>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let default_adj = MediaAdjustments::default();
            guard.apply_media_adjustments(adjustments.unwrap_or(&default_adj));
        }
    }

    pub fn set_track_counts(
        &mut self,
        audio_tracks: usize,
        subtitle_tracks: usize,
        cx: &mut Context<Self>,
    ) {
        self.audio_track_count = audio_tracks;
        self.subtitle_track_count = subtitle_tracks;
        self.selected_audio_track = None;
        self.selected_subtitle_track = None;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_audio_track(None);
            let _ = guard.set_subtitle_track(None);
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load_item(
        &mut self,
        item_id: QueueItemId,
        path: &Path,
        fps: Option<f64>,
        dimensions: Option<(u32, u32)>,
        duration: Option<f64>,
        trim: TrimPlan,
        crop: Option<CropRect>,
        ffmpeg_path: Option<PathBuf>,
        ffprobe_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.active_item_id = Some(item_id);
        self.loaded_file = Some(path.to_path_buf());
        self.source_fps = fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(25.0);
        self.source_dimensions = dimensions;
        self.trim = trim.clone();
        self.crop = crop;
        self.current_frame = None;
        self.filmstrip = None;
        self.waveform = None;
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.keyframes = KeyframeIndex::default();
        self.peak_hold_l_db = METER_FLOOR_DB;
        self.peak_hold_r_db = METER_FLOOR_DB;
        self.state = MpvState {
            position: trim.start.unwrap_or(0.0),
            duration: duration.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0),
            ..Default::default()
        };

        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            if let Err(err) = guard.load_file_at(path, trim.start) {
                tracing::warn!("libmpv load_file_at failed: {err}");
                self.init_error = Some(err.to_string());
            } else {
                self.init_error = None;
                let _ = guard.set_ab_loop(trim.start, trim.end);
            }
        }

        // Generate filmstrip & audio waveform asynchronously on background threads
        if let Some(ffmpeg) = ffmpeg_path {
            let clip_path = path.to_path_buf();
            let ff_strip = ffmpeg.clone();
            cx.spawn(async move |this, cx| {
                let strip = cx
                    .background_executor()
                    .spawn(async move {
                        extract_filmstrip_png(&ff_strip, &clip_path, duration, 8, 96, 54)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;

                if let Some(img) = strip {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.filmstrip = Some(img);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();

            let clip_wave = path.to_path_buf();
            let ff_wave = ffmpeg.clone();
            cx.spawn(async move |this, cx| {
                let wave = cx
                    .background_executor()
                    .spawn(async move {
                        extract_waveform_png(&ff_wave, &clip_wave, 760, 48)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;

                if let Some(img) = wave {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.waveform = Some(img);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();

            let clip_meter = path.to_path_buf();
            let ffmpeg_spec = ffmpeg.clone();
            let clip_spec = path.to_path_buf();
            let ffmpeg_lufs = ffmpeg.clone();
            let clip_lufs = path.to_path_buf();
            cx.spawn(async move |this, cx| {
                let track = cx
                    .background_executor()
                    .spawn(async move {
                        extract_audio_meter_track_with_channels(&ffmpeg, &clip_meter, Some(2), 50)
                            .ok()
                    })
                    .await;

                if let Some(meter) = track {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.audio_meter = Some(meter);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();

            cx.spawn(async move |this, cx| {
                let spec = cx
                    .background_executor()
                    .spawn(async move {
                        extract_audio_spectrum_track(&ffmpeg_spec, &clip_spec, SPECTRUM_BANDS, 15.0)
                            .ok()
                    })
                    .await;

                if let Some(spectrum) = spec {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.audio_spectrum = Some(spectrum);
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
                        extract_playback_lufs_timeline(&ffmpeg_lufs, &clip_lufs, Some(2)).ok()
                    })
                    .await;

                if let Some(timeline) = lufs {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.session_lufs = Some(timeline);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }

        // Fast packet-level I-frame / keyframe scan for lossless Stream Copy trim snapping
        if let Some(ffprobe) = ffprobe_path {
            let clip_kf = path.to_path_buf();
            cx.spawn(async move |this, cx| {
                let idx = cx
                    .background_executor()
                    .spawn(async move { probe_keyframes(&ffprobe, &clip_kf).ok() })
                    .await;
                if let Some(kf) = idx {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id) {
                            view.keyframes = kf;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }

        cx.notify();
    }

    /// Synchronizes trim/crop when changed externally (e.g. reset or another item selected).
    pub fn sync_item_edits(&mut self, item_id: QueueItemId, trim: TrimPlan, crop: Option<CropRect>, cx: &mut Context<Self>) {
        if self.active_item_id != Some(item_id) {
            return;
        }
        self.trim = trim.clone();
        self.crop = crop;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_ab_loop(trim.start, trim.end);
        }
        cx.notify();
    }

    /// Stops playback and unloads the currently loaded clip (e.g. when deleted or queue cleared).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_paused(true);
            let _ = guard.stop();
        }
        self.active_item_id = None;
        self.loaded_file = None;
        self.current_frame = None;
        self.filmstrip = None;
        self.waveform = None;
        self.keyframes = KeyframeIndex::default();
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.trim = TrimPlan::default();
        self.crop = None;
        self.state = MpvState::default();
        self.audio_track_count = 0;
        self.subtitle_track_count = 0;
        self.selected_audio_track = None;
        self.selected_subtitle_track = None;
        cx.notify();
    }

    pub fn pause_playback(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_paused(true);
            self.state = guard.state();
        }
        cx.notify();
    }

    pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.toggle_pause();
            self.state = guard.state();
        }
        cx.notify();
    }

    pub fn shuttle_jkl(&mut self, dir: i8, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let _ = guard.shuttle_jkl(dir);
            self.state = guard.state();
        }
        cx.notify();
    }

    pub fn step_frame(&mut self, forward: bool, cx: &mut Context<Self>) {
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

    pub fn seek_absolute(&mut self, secs: f64, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.seek_absolute(secs);
            self.state = guard.state();
        }
        cx.notify();
    }

    fn set_trim_in(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let pos = self.state.position.max(0.0);
        let mut next = self.trim.clone();
        next.start = if pos <= 0.02 { None } else { Some(pos) };
        if let (Some(s), Some(e)) = (next.start, next.end)
            && e <= s + 0.05
        {
            next.end = None;
        }
        self.apply_trim(item_id, next, cx);
    }

    fn set_trim_out(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let pos = self.state.position.max(0.0);
        if pos <= 0.05 {
            return;
        }
        let mut next = self.trim.clone();
        next.end = Some(pos);
        if let (Some(s), Some(e)) = (next.start, next.end)
            && s >= e - 0.05
        {
            next.start = None;
        }
        self.apply_trim(item_id, next, cx);
    }

    fn clear_trim(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        self.apply_trim(item_id, TrimPlan::default(), cx);
    }

    fn apply_trim(&mut self, item_id: QueueItemId, trim: TrimPlan, cx: &mut Context<Self>) {
        self.trim = trim.clone();
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_ab_loop(trim.start, trim.end);
        }
        cx.emit(MpvPreviewEvent::TrimChanged { item_id, trim });
        cx.notify();
    }

    fn select_crop_aspect(&mut self, aspect: CropAspectPreset, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let (src_w, src_h) = self.source_dimensions.unwrap_or((1920, 1080));
        let next = if aspect == CropAspectPreset::Original {
            None
        } else {
            CropRect::centered_for_aspect(src_w, src_h, aspect)
        };
        self.crop = next.clone();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn jump_prev_keyframe(&mut self, cx: &mut Context<Self>) {
        if let Some(ts) = self.keyframes.previous_before(self.state.position) {
            self.seek_absolute(ts, cx);
        }
    }

    fn jump_next_keyframe(&mut self, cx: &mut Context<Self>) {
        if let Some(ts) = self.keyframes.next_after(self.state.position) {
            self.seek_absolute(ts, cx);
        }
    }

    fn snap_trim_to_keyframes(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        if self.keyframes.is_empty() || (self.trim.start.is_none() && self.trim.end.is_none()) {
            return;
        }
        let dur = (self.state.duration > 0.0).then_some(self.state.duration);
        let snapped = self.keyframes.snap_trim_lossless(&self.trim, dur);
        self.trim = snapped.clone();
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_ab_loop(snapped.start, snapped.end);
        }
        cx.emit(MpvPreviewEvent::TrimChanged {
            item_id,
            trim: snapped,
        });
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_muted(self.muted);
        }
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
        cx.notify();
    }

    fn cycle_audio_track(&mut self, cx: &mut Context<Self>) {
        if self.audio_track_count <= 1 {
            return;
        }
        let next = match self.selected_audio_track {
            None => Some(1),
            Some(n) if n < self.audio_track_count => Some(n + 1),
            _ => None,
        };
        self.selected_audio_track = next;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_audio_track(next);
        }
        cx.notify();
    }

    fn cycle_subtitle_track(&mut self, cx: &mut Context<Self>) {
        if self.subtitle_track_count == 0 {
            return;
        }
        let next = match self.selected_subtitle_track {
            None => Some(1),
            Some(n) if n < self.subtitle_track_count => Some(n + 1),
            _ => None,
        };
        self.selected_subtitle_track = next;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_subtitle_track(next);
        }
        cx.notify();
    }

    fn nudge_crop(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let Some(mut crop) = self.crop.clone() else {
            return;
        };
        crop.x = (crop.x + dx).clamp(0.0, (1.0 - crop.width).max(0.0));
        crop.y = (crop.y + dy).clamp(0.0, (1.0 - crop.height).max(0.0));
        let next = Some(crop);
        self.crop = next.clone();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn scale_crop(&mut self, factor: f64, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let Some(mut crop) = self.crop.clone() else {
            return;
        };
        let center_x = crop.x + crop.width * 0.5;
        let center_y = crop.y + crop.height * 0.5;
        let max_scale = (1.0 / crop.width.max(0.01)).min(1.0 / crop.height.max(0.01));
        let min_scale = (0.1 / crop.width.max(0.01)).max(0.1 / crop.height.max(0.01));
        let applied = factor.clamp(min_scale.min(max_scale), max_scale);
        let new_w = (crop.width * applied).clamp(0.1, 1.0);
        let new_h = (crop.height * applied).clamp(0.1, 1.0);
        crop.width = new_w;
        crop.height = new_h;
        crop.x = (center_x - new_w * 0.5).clamp(0.0, (1.0 - new_w).max(0.0));
        crop.y = (center_y - new_h * 0.5).clamp(0.0, (1.0 - new_h).max(0.0));
        let next = if crop.is_full_frame() { None } else { Some(crop) };
        self.crop = next.clone();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn center_crop(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let Some(mut crop) = self.crop.clone() else {
            return;
        };
        crop.x = ((1.0 - crop.width) * 0.5).max(0.0);
        crop.y = ((1.0 - crop.height) * 0.5).max(0.0);
        let next = Some(crop);
        self.crop = next.clone();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let alt = event.keystroke.modifiers.alt;
        let shift = event.keystroke.modifiers.shift;

        if let Some(cmd) = self.shortcuts.resolve(
            ShortcutScope::Preview,
            &event.keystroke.key,
            primary,
            alt,
            shift,
        ) {
            match cmd {
                ShortcutCommand::PreviewPlayPause => self.toggle_pause(cx),
                ShortcutCommand::PreviewStepBack => self.step_frame(false, cx),
                ShortcutCommand::PreviewStepForward => self.step_frame(true, cx),
                ShortcutCommand::PreviewSetIn => self.set_trim_in(cx),
                ShortcutCommand::PreviewSetOut => self.set_trim_out(cx),
                ShortcutCommand::PreviewClearTrim => self.clear_trim(cx),
                ShortcutCommand::PreviewPrevKeyframe => self.jump_prev_keyframe(cx),
                ShortcutCommand::PreviewNextKeyframe => self.jump_next_keyframe(cx),
                ShortcutCommand::PreviewSnapTrimKeyframes => self.snap_trim_to_keyframes(cx),
                ShortcutCommand::PreviewScreenshot => {
                    if let Some(item_id) = self.active_item_id {
                        cx.emit(MpvPreviewEvent::TakeScreenshot {
                            item_id,
                            timestamp_secs: self.state.position.max(0.0),
                        });
                    }
                }
                ShortcutCommand::PreviewToggleFullscreen => {
                    if let Some(item_id) = self.active_item_id {
                        cx.emit(MpvPreviewEvent::OpenFullscreen { item_id });
                    }
                }
                ShortcutCommand::PreviewToggleMute => self.toggle_mute(cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        if primary || alt {
            return;
        }
        let norm_key = amc_core::normalize_key(&event.keystroke.key);
        match norm_key.as_str() {
            "j" => self.shuttle_jkl(-1, cx),
            "k" => self.shuttle_jkl(0, cx),
            "l" => self.shuttle_jkl(1, cx),
            "home" => self.seek_absolute(self.trim.start.unwrap_or(0.0), cx),
            "end" => {
                let target = self.trim.end.unwrap_or(self.state.duration);
                self.seek_absolute(target, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn start_render_loop(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone() else {
            return;
        };

        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;

                let player_bg = player.clone();
                let tick = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(guard) = player_bg.lock() else {
                            return None;
                        };
                        let state = guard.state();
                        let frame = if guard.has_frame_update() {
                            guard
                                .render_rgba(640, 360)
                                .ok()
                                .and_then(mpv_frame_to_render_image)
                        } else {
                            None
                        };
                        Some((state, frame))
                    })
                    .await;

                let Some((state, maybe_frame)) = tick else {
                    continue;
                };

                let updated = this.update(cx, |view, cx| {
                    let changed = maybe_frame.is_some()
                        || (view.state.position - state.position).abs() > 0.02
                        || view.state.paused != state.paused
                        || (view.state.speed - state.speed).abs() > 0.01
                        || view.state.reverse != state.reverse
                        || (view.state.duration - state.duration).abs() > 0.05;
                    view.state = state;
                    let mut peak_changed = false;
                    if let Some(meter) = &view.audio_meter {
                        let prev_l = view.peak_hold_l_db;
                        let prev_r = view.peak_hold_r_db;
                        let sample = if !view.state.paused {
                            meter.sample_at(view.state.position).unwrap_or_default()
                        } else {
                            AudioMeterSample::default()
                        };
                        view.peak_hold_l_db =
                            (view.peak_hold_l_db - 0.6).max(sample.left_peak_db).max(METER_FLOOR_DB);
                        view.peak_hold_r_db =
                            (view.peak_hold_r_db - 0.6).max(sample.right_peak_db).max(METER_FLOOR_DB);
                        peak_changed = (prev_l - view.peak_hold_l_db).abs() > 0.05
                            || (prev_r - view.peak_hold_r_db).abs() > 0.05;
                    }
                    if let Some(img) = maybe_frame {
                        view.current_frame = Some(img);
                    }
                    if changed || peak_changed {
                        cx.notify();
                    }
                });

                if updated.is_err() {
                    break;
                }
            }
        });

        self._poll_task = Some(task);
    }

    /// Renders the visual crop overlay box positioned accurately inside the letterboxed viewport.
    fn render_crop_overlay(&self, viewport_w: f32, viewport_h: f32) -> Option<AnyElement> {
        let crop = self.crop.as_ref()?;
        if crop.is_full_frame() {
            return None;
        }
        let (src_w, src_h) = self.source_dimensions.unwrap_or((1920, 1080));
        let src_aspect = (src_w.max(1) as f32) / (src_h.max(1) as f32);
        let vp_aspect = viewport_w / viewport_h;

        let (pic_w, pic_h) = if src_aspect > vp_aspect {
            (viewport_w, viewport_w / src_aspect)
        } else {
            (viewport_h * src_aspect, viewport_h)
        };
        let pic_x = (viewport_w - pic_w) * 0.5;
        let pic_y = (viewport_h - pic_h) * 0.5;

        let cx0 = pic_x + (crop.x as f32) * pic_w;
        let cy0 = pic_y + (crop.y as f32) * pic_h;
        let cw = (crop.width as f32) * pic_w;
        let ch = (crop.height as f32) * pic_h;

        let dim = rgba(0x00000099);

        Some(
            div()
                .absolute()
                .inset_0()
                // Top mask
                .child(
                    div()
                        .absolute()
                        .left(px(pic_x))
                        .top(px(pic_y))
                        .w(px(pic_w))
                        .h(px((cy0 - pic_y).max(0.0)))
                        .bg(dim),
                )
                // Bottom mask
                .child(
                    div()
                        .absolute()
                        .left(px(pic_x))
                        .top(px(cy0 + ch))
                        .w(px(pic_w))
                        .h(px(((pic_y + pic_h) - (cy0 + ch)).max(0.0)))
                        .bg(dim),
                )
                // Left mask
                .child(
                    div()
                        .absolute()
                        .left(px(pic_x))
                        .top(px(cy0))
                        .w(px((cx0 - pic_x).max(0.0)))
                        .h(px(ch))
                        .bg(dim),
                )
                // Right mask
                .child(
                    div()
                        .absolute()
                        .left(px(cx0 + cw))
                        .top(px(cy0))
                        .w(px(((pic_x + pic_w) - (cx0 + cw)).max(0.0)))
                        .h(px(ch))
                        .bg(dim),
                )
                // Crisp crop frame border
                .child(
                    div()
                        .absolute()
                        .left(px(cx0))
                        .top(px(cy0))
                        .w(px(cw))
                        .h(px(ch))
                        .border_2()
                        .border_color(rgb(0xf59e0b)),
                )
                .into_any_element(),
        )
    }
}

impl Render for MpvPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_focused = self.focus_handle.is_focused(window);
        let dur = self.state.duration.max(0.0);
        let pos_frac = if dur > 0.0 {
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

        let tc = format_timecode(self.state.position, self.source_fps);
        let dur_str = format_duration(dur);
        let pos_str = format_duration(self.state.position);
        let play_label = if self.state.paused { "Play" } else { "Pause" };

        let speed_badge = if !self.state.paused && (self.state.reverse || (self.state.speed - 1.0).abs() > 0.05) {
            Some(if self.state.reverse {
                format!("◀ {:.1}x", self.state.speed)
            } else {
                format!("{:.1}x ▶", self.state.speed)
            })
        } else {
            None
        };

        let active_crop_preset = match self.crop.as_ref() {
            None => Some(CropAspectPreset::Original),
            Some(c) if c.is_full_frame() => Some(CropAspectPreset::Original),
            Some(c) => c.preset,
        };

        let viewport_w = 760.0_f32;
        let viewport_h = 428.0_f32;
        let crop_overlay = self.render_crop_overlay(viewport_w, viewport_h);

        let timeline_bounds_paint = self.timeline_bounds.clone();
        let timeline_bounds_click = self.timeline_bounds.clone();

        let trim_summary = if has_trim {
            let s = self.trim.start.unwrap_or(0.0);
            let e = self.trim.end.unwrap_or(dur);
            let eff = (e - s).max(0.0);
            format!(
                "In {} → Out {} ({})",
                format_duration(s),
                format_duration(e),
                format_duration(eff)
            )
        } else {
            "Keys: Space · J/K/L · I/O · Shift+K snap · S shot · ←/→".to_string()
        };

        let has_spectrum = self.audio_spectrum.is_some();
        let show_spectrum = self.show_spectrum && has_spectrum;
        let live_meter = if show_spectrum {
            self.audio_spectrum.as_ref().map(|spec| {
                let bands: Vec<f32> = if !self.state.paused {
                    spec.bands_at(self.state.position)
                        .map(|s| s.to_vec())
                        .unwrap_or_else(|| vec![0.0; spec.band_count])
                } else {
                    vec![0.0; spec.band_count]
                };
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(design::radius::SM)
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .shadow(design::shadow::well_inset())
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .h(px(28.0))
                            .flex()
                            .items_end()
                            .gap(px(2.0))
                            .children(bands.into_iter().enumerate().map(|(idx, mag)| {
                                let h_px = (mag.clamp(0.0, 1.0) * 26.0).max(2.0);
                                let color = if mag > 0.85 {
                                    rgb(0xf43f5e)
                                } else if mag > 0.6 {
                                    rgb(0xf59e0b)
                                } else if idx % 2 == 0 {
                                    rgb(0x38bdf8)
                                } else {
                                    rgb(0x22d3ee)
                                };
                                div()
                                    .flex_1()
                                    .h(px(h_px))
                                    .rounded_t(px(1.5))
                                    .bg(color)
                            })),
                    )
                    .child(
                        Button::new("mpv-viz-to-vu")
                            .ghost()
                            .xsmall()
                            .label("VU")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_spectrum = false;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
        } else {
            self.audio_meter.as_ref().map(|meter| {
                let sample = if !self.state.paused {
                    meter.sample_at(self.state.position).unwrap_or_default()
                } else {
                    AudioMeterSample::default()
                };
                let vu = render_stereo_audio_meter(
                    sample,
                    self.peak_hold_l_db,
                    self.peak_hold_r_db,
                    theme.mono_font_family.clone(),
                    theme.border,
                    theme.muted_foreground,
                );
                let lufs_badge = if self.show_session_lufs {
                    self.session_lufs.as_ref().and_then(|tl| {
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
                    })
                } else {
                    None
                };
                let has_lufs = self.session_lufs.is_some();
                if has_spectrum || has_lufs {
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().flex_1().min_w_0().child(vu))
                                .when(has_lufs, |el| {
                                    let active = self.show_session_lufs;
                                    let btn = Button::new("mpv-viz-lufs")
                                        .xsmall()
                                        .label("LUFS");
                                    let btn = if active { btn.primary() } else { btn.ghost() };
                                    el.child(btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.show_session_lufs = !this.show_session_lufs;
                                        cx.notify();
                                    })))
                                })
                                .when(has_spectrum, |el| {
                                    el.child(
                                        Button::new("mpv-viz-to-fft")
                                            .ghost()
                                            .xsmall()
                                            .label("FFT")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_spectrum = true;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                        .when_some(lufs_badge, |el, badge| {
                            el.child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(design::radius::XS)
                                    .bg(design::surface::WELL)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(rgb(0x38bdf8))
                                    .child(badge),
                            )
                        })
                        .into_any_element()
                } else {
                    vu
                }
            })
        };

        div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                }),
            )
            .flex()
            .flex_col()
            .gap_2()
            .child(
                // Centered 16:9 video viewport container with crop overlay, speed indicator, and timecode HUD
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .w(px(viewport_w))
                            .max_w_full()
                            .h(px(viewport_h))
                            .rounded(design::radius::LG)
                            .overflow_hidden()
                            .bg(design::surface::WELL)
                            .border(design::HAIRLINE)
                            .border_color(if is_focused {
                                Hsla::from(design::ring::SELECTED)
                            } else {
                                Hsla::from(design::ring::DEFAULT)
                            })
                            .shadow(design::shadow::well_inset())
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(self.current_frame.clone(), |el, frame| {
                                el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                            })
                            .when(self.current_frame.is_none(), |el| {
                                let msg = if let Some(err) = &self.init_error {
                                    format!("libmpv unavailable: {err}")
                                } else if self.loaded_file.is_some() {
                                    "Decoding preview frame...".to_string()
                                } else {
                                    "Click Preview on any queued clip to load libmpv".to_string()
                                };
                                el.child(
                                    div()
                                        .w_full()
                                        .max_w(px(620.0))
                                        .px_6()
                                        .text_center()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(msg),
                                )
                            })
                            .when_some(crop_overlay, |el, overlay| el.child(overlay))
                            .when_some(speed_badge, |el, badge| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_2()
                                        .left_2()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(rgba(0xf59e0bcc))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0x111216))
                                        .child(badge),
                                )
                            })
                            .child(
                                div()
                                    .absolute()
                                    .bottom_2()
                                    .right_2()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(design::radius::XS)
                                    .bg(design::surface::MEDIA_OVERLAY)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::DEFAULT)
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(rgb(0xf5f5f5))
                                    .child(tc),
                            ),
                    ),
            )
            // Interactive Filmstrip Trim Timeline (click anywhere to seek)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(52.0))
                    .rounded(design::radius::SM)
                    .overflow_hidden()
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::SUBTLE)
                    .shadow(design::shadow::well_inset())
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let bounds_cell = timeline_bounds_click.clone();
                            move |this, ev: &MouseDownEvent, window, cx| {
                                this.focus_handle.focus(window, cx);
                                this.is_scrubbing = true;
                                let bounds = bounds_cell.get();
                                let w = f32::from(bounds.size.width).max(1.0);
                                let rel_x = (f32::from(ev.position.x) - f32::from(bounds.origin.x))
                                    .clamp(0.0, w);
                                let frac = (rel_x / w) as f64;
                                let target = frac * this.state.duration.max(0.0);
                                this.seek_absolute(target, cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if !this.is_scrubbing {
                            return;
                        }
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.is_scrubbing = false;
                            return;
                        }
                        let bounds = timeline_bounds_click.get();
                        let w = f32::from(bounds.size.width).max(1.0);
                        let rel_x =
                            (f32::from(ev.position.x) - f32::from(bounds.origin.x)).clamp(0.0, w);
                        let frac = (rel_x / w) as f64;
                        let target = frac * this.state.duration.max(0.0);
                        this.seek_absolute(target, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            this.is_scrubbing = false;
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            this.is_scrubbing = false;
                        }),
                    )
                    // Background filmstrip image
                    .when(
                        matches!(
                            self.timeline_layer,
                            TimelineLayer::Both | TimelineLayer::Filmstrip
                        ),
                        |el| {
                            el.when_some(self.filmstrip.clone(), |el, strip| {
                                el.child(img(strip).size_full().object_fit(ObjectFit::Fill))
                            })
                        },
                    )
                    // Audio waveform overlay
                    .when(
                        matches!(
                            self.timeline_layer,
                            TimelineLayer::Both | TimelineLayer::Waveform
                        ),
                        |el| {
                            el.when_some(self.waveform.clone(), |el, wave| {
                                let alpha = if self.timeline_layer == TimelineLayer::Both {
                                    0.65
                                } else {
                                    0.95
                                };
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .opacity(alpha)
                                        .child(img(wave).size_full().object_fit(ObjectFit::Fill)),
                                )
                            })
                        },
                    )
                    // Bounds recorder canvas (transparent)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                timeline_bounds_paint.set(bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    // Left trimmed-out dim region
                    .when(in_frac > 0.002, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(relative(in_frac))
                                .bg(rgba(0x000000aa)),
                        )
                    })
                    // Right trimmed-out dim region
                    .when(out_frac < 0.998, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(relative(out_frac))
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .bg(rgba(0x000000aa)),
                        )
                    })
                    // Active trim selection border
                    .when(has_trim, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(relative(in_frac))
                                .top_0()
                                .bottom_0()
                                .w(relative((out_frac - in_frac).max(0.005)))
                                .border_2()
                                .border_color(rgb(0xf59e0b)),
                        )
                    })
                    // Subtle keyframe tick markers along the bottom edge (subsampled if > 140 keyframes)
                    .when(!self.keyframes.is_empty() && dur > 0.0, |el| {
                        let kf_list = &self.keyframes.timestamps;
                        let step = (kf_list.len() / 140).max(1);
                        let ticks: Vec<f32> = kf_list
                            .iter()
                            .step_by(step)
                            .map(|&ts| ((ts / dur).clamp(0.0, 0.996)) as f32)
                            .collect();
                        el.children(ticks.into_iter().map(|frac| {
                            div()
                                .absolute()
                                .left(relative(frac))
                                .bottom_0()
                                .h(px(6.0))
                                .w(px(1.5))
                                .bg(rgba(0xfbbf24bb))
                        }))
                    })
                    // Playhead needle (clamped so the 2px line remains visible at 100%)
                    .child(
                        div()
                            .absolute()
                            .left(relative(pos_frac.min(0.992)))
                            .top_0()
                            .bottom_0()
                            .w(px(2.0))
                            .bg(rgb(0xffffff)),
                    ),
            )
            // Live stereo dBFS VU meter (when clip has audio)
            .when_some(live_meter, |el, meter| el.child(meter))
            // Transport controls row (JKL + frame stepping + duration)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Button::new("mpv-j")
                                    .ghost()
                                    .xsmall()
                                    .label("J ◀◀")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shuttle_jkl(-1, cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-back-1f")
                                    .ghost()
                                    .xsmall()
                                    .label("-1f")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_frame(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-play-pause")
                                    .primary()
                                    .xsmall()
                                    .label(play_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_pause(cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-fwd-1f")
                                    .ghost()
                                    .xsmall()
                                    .label("+1f")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_frame(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-l")
                                    .ghost()
                                    .xsmall()
                                    .label("▶▶ L")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shuttle_jkl(1, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{pos_str} / {dur_str}")),
                            )
                            .child(
                                Button::new("mpv-mute")
                                    .ghost()
                                    .xsmall()
                                    .label(if self.muted {
                                        "🔇"
                                    } else {
                                        "🔊"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_mute(cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-vol-dn")
                                    .ghost()
                                    .xsmall()
                                    .label("−")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_volume(-10.0, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(if self.muted {
                                        "0%".to_string()
                                    } else {
                                        format!("{:.0}%", self.volume_pct)
                                    }),
                            )
                            .child(
                                Button::new("mpv-vol-up")
                                    .ghost()
                                    .xsmall()
                                    .label("+")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_volume(10.0, cx);
                                    })),
                            )
                            .when(self.audio_track_count > 1, |el| {
                                let label = match self.selected_audio_track {
                                    None => format!("A:Auto/{}", self.audio_track_count),
                                    Some(n) => format!("A:{n}/{}", self.audio_track_count),
                                };
                                el.child(
                                    Button::new("mpv-audio-track")
                                        .ghost()
                                        .xsmall()
                                        .label(label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cycle_audio_track(cx);
                                        })),
                                )
                            })
                            .when(self.subtitle_track_count > 0, |el| {
                                let label = match self.selected_subtitle_track {
                                    None => "Sub:Off".to_string(),
                                    Some(n) => format!("Sub:{n}/{}", self.subtitle_track_count),
                                };
                                el.child(
                                    Button::new("mpv-sub-track")
                                        .ghost()
                                        .xsmall()
                                        .label(label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cycle_subtitle_track(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("mpv-timeline-layer")
                                    .ghost()
                                    .xsmall()
                                    .label(self.timeline_layer.label())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.timeline_layer = this.timeline_layer.next();
                                        cx.notify();
                                    })),
                            )
                            .when_some(self.active_item_id, |el, id| {
                                el.child(
                                    Button::new("mpv-snapshot")
                                        .outline()
                                        .xsmall()
                                        .label("Snap")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let ts = this.state.position.max(0.0);
                                            cx.emit(MpvPreviewEvent::TakeScreenshot {
                                                item_id: id,
                                                timestamp_secs: ts,
                                            });
                                        })),
                                )
                                .child(
                                    Button::new("mpv-fullscreen")
                                        .outline()
                                        .xsmall()
                                        .label("⛶")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(MpvPreviewEvent::OpenFullscreen { item_id: id });
                                        })),
                                )
                            }),
                    ),
            )
            // Trim In / Out row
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
                            .gap_1()
                            .child(
                                Button::new("trim-set-in")
                                    .outline()
                                    .xsmall()
                                    .label("Set In [I]")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_trim_in(cx);
                                    })),
                            )
                            .child(
                                Button::new("trim-set-out")
                                    .outline()
                                    .xsmall()
                                    .label("Set Out [O]")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_trim_out(cx);
                                    })),
                            )
                            .when(has_trim, |el| {
                                el.child(
                                    Button::new("trim-clear")
                                        .ghost()
                                        .xsmall()
                                        .label("Clear")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_trim(cx);
                                        })),
                                )
                            })
                            .when(!self.keyframes.is_empty(), |el| {
                                el.child(
                                    Button::new("kf-prev")
                                        .ghost()
                                        .xsmall()
                                        .label("◀ KF")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.jump_prev_keyframe(cx);
                                        })),
                                )
                                .child(
                                    Button::new("kf-next")
                                        .ghost()
                                        .xsmall()
                                        .label("KF ▶")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.jump_next_keyframe(cx);
                                        })),
                                )
                                .when(has_trim, |b| {
                                    b.child(
                                        Button::new("kf-snap-trim")
                                            .outline()
                                            .xsmall()
                                            .label("Snap KF")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.snap_trim_to_keyframes(cx);
                                            })),
                                    )
                                })
                            }),
                    )
                    .child({
                        let kf_suffix = if let Some(gop) = self.keyframes.average_gop_seconds() {
                            format!(" · {} KF ({gop:.1}s GOP)", self.keyframes.len())
                        } else if !self.keyframes.is_empty() {
                            format!(" · {} KF", self.keyframes.len())
                        } else {
                            String::new()
                        };
                        div()
                            .text_xs()
                            .text_color(if has_trim {
                                Hsla::from(rgb(0xfbbf24))
                            } else {
                                theme.muted_foreground
                            })
                            .truncate()
                            .child(format!("{trim_summary}{kf_suffix}"))
                    }),
            )
            // Quick Crop Aspect Ratio strip
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .mr_1()
                            .child("Crop:"),
                    )
                    .children(CropAspectPreset::ALL.iter().copied().map(|aspect| {
                        let active = active_crop_preset == Some(aspect);
                        let btn = Button::new(SharedString::from(format!("crop-{:?}", aspect)))
                            .xsmall()
                            .label(aspect.label());
                        let btn = if active { btn.primary() } else { btn.ghost() };
                        btn.on_click(cx.listener(move |this, _, _, cx| {
                            this.select_crop_aspect(aspect, cx);
                        }))
                    }))
                    .when(self.crop.as_ref().is_some_and(|c| !c.is_full_frame()), |el| {
                        el.child(
                            Button::new("crop-left")
                                .ghost()
                                .xsmall()
                                .label("◀")
                                .on_click(cx.listener(|this, _, _, cx| this.nudge_crop(-0.025, 0.0, cx))),
                        )
                        .child(
                            Button::new("crop-right")
                                .ghost()
                                .xsmall()
                                .label("▶")
                                .on_click(cx.listener(|this, _, _, cx| this.nudge_crop(0.025, 0.0, cx))),
                        )
                        .child(
                            Button::new("crop-up")
                                .ghost()
                                .xsmall()
                                .label("▲")
                                .on_click(cx.listener(|this, _, _, cx| this.nudge_crop(0.0, -0.025, cx))),
                        )
                        .child(
                            Button::new("crop-down")
                                .ghost()
                                .xsmall()
                                .label("▼")
                                .on_click(cx.listener(|this, _, _, cx| this.nudge_crop(0.0, 0.025, cx))),
                        )
                        .child(
                            Button::new("crop-shrink")
                                .ghost()
                                .xsmall()
                                .label("−")
                                .on_click(cx.listener(|this, _, _, cx| this.scale_crop(0.92, cx))),
                        )
                        .child(
                            Button::new("crop-grow")
                                .ghost()
                                .xsmall()
                                .label("+")
                                .on_click(cx.listener(|this, _, _, cx| this.scale_crop(1.08, cx))),
                        )
                        .child(
                            Button::new("crop-center")
                                .ghost()
                                .xsmall()
                                .label("Center")
                                .on_click(cx.listener(|this, _, _, cx| this.center_crop(cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn timeline_layer_cycles_through_all_modes() {
        assert_eq!(TimelineLayer::Both.next(), TimelineLayer::Waveform);
        assert_eq!(TimelineLayer::Waveform.next(), TimelineLayer::Filmstrip);
        assert_eq!(TimelineLayer::Filmstrip.next(), TimelineLayer::Both);
        assert_eq!(TimelineLayer::Both.label(), "Strip+Wave");
        assert_eq!(TimelineLayer::Waveform.label(), "Wave");
        assert_eq!(TimelineLayer::Filmstrip.label(), "Strip");
    }

    #[::core::prelude::v1::test]
    fn mpv_frame_to_render_image_rejects_empty_and_accepts_valid_rgba() {
        let bad = MpvFrame {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        assert!(mpv_frame_to_render_image(bad).is_none());

        let good = MpvFrame {
            width: 2,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        };
        assert!(mpv_frame_to_render_image(good).is_some());
    }
}
