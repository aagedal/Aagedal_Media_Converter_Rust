use crate::mpv_preview::png_bytes_to_render_image;
use crate::design;
use crate::queue_card::render_draggable_file_chip;
use amc_core::{
    CaptureAspectLock, CaptureAudioCodec, CaptureAudioDevice, CaptureBackend, CaptureColorSpace, CaptureDisplay,
    CaptureFrameRate, CapturePreset, CaptureQuality, CaptureRegion, CaptureRequest,
    CaptureSettings, ScheduledCapture, ScheduledCaptureQueue, default_capture_dir, format_bytes,
    format_duration, format_wall_clock_hhmm, format_wall_clock_with_day,
    generate_capture_output_path, generate_screenshot_output_path, local_utc_offset_at,
    minute_start, parse_wall_clock_hhmm_to_delay_secs,
};
use amc_media::{
    CAPTURE_METER_FLOOR_DB, CaptureAudioLevels, CaptureCapabilities, CaptureLevelMonitor,
    CaptureMeterSource, MediaBinaries, ScreenCaptureSession, capture_meter_command,
    capture_preview_png, discover_audio_apps,
    discover_audio_devices, discover_capture_displays, pick_region_interactive,
    take_screenshot_to_file,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum CaptureEvent {
    EnqueueRecording(PathBuf),
    OpenInTimeline(PathBuf),
    SettingsChanged(CaptureSettings),
    RecordingStateChanged {
        is_recording: bool,
        elapsed_secs: f64,
    },
    Close,
    /// The title-bar recording pill asked to show the Capture page.
    ShowCapturePage,
}

/// Recording clock for the title-bar pill: "4:05", or "1:02:03" from an hour on.
fn format_recording_clock(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
    } else {
        format!("{}:{:02}", total / 60, total % 60)
    }
}

#[derive(Clone)]
struct CompletedCaptureItem {
    id: Uuid,
    path: PathBuf,
    duration_secs: Option<f64>,
    size_bytes: u64,
    is_screenshot: bool,
    preview_thumb: Option<Arc<RenderImage>>,
}

const AUTO_STOP_PRESETS: &[(Option<u64>, &str)] = &[
    (None, "Unlimited"),
    (Some(60), "1 min"),
    (Some(300), "5 min"),
    (Some(900), "15 min"),
    (Some(1800), "30 min"),
    (Some(3600), "60 min"),
];

const SCHEDULE_DELAY_OPTIONS: &[(u64, &str)] = &[
    (60, "In 1m"),
    (300, "In 5m"),
    (900, "In 15m"),
    (1800, "In 30m"),
];

const SCHEDULE_DURATION_OPTIONS: &[(Option<u64>, &str)] = &[
    (Some(60), "1m"),
    (Some(300), "5m"),
    (Some(900), "15m"),
    (Some(1800), "30m"),
    (None, "Until Stopped"),
];

pub struct CaptureView {
    binaries: MediaBinaries,
    caps: CaptureCapabilities,
    selected_backend: Option<CaptureBackend>,
    displays: Vec<CaptureDisplay>,
    selected_display_idx: usize,
    audio_devices: Vec<CaptureAudioDevice>,
    /// Applications playing sound, for "Exclude Sound" (GPU Screen Recorder).
    audio_apps: Vec<String>,
    settings: CaptureSettings,

    // Preview & active recording state
    preview_image: Option<Arc<RenderImage>>,
    is_refreshing_preview: bool,
    is_picking_region: bool,
    active_session: Option<Arc<Mutex<Option<ScreenCaptureSession>>>>,
    active_output_path: Option<PathBuf>,
    active_auto_stop_secs: Option<u64>,
    active_auto_enqueue: bool,
    is_recording: bool,
    is_stopping: bool,
    elapsed_secs: f64,
    live_size_bytes: u64,

    // Scheduled capture queue
    schedule_queue: ScheduledCaptureQueue,
    schedule_delay_secs: u64,
    schedule_duration_secs: Option<u64>,
    /// Absolute start set by editing an entry, the HH:MM field or the suggested slot after
    /// the last entry; `None` starts `schedule_delay_secs` from now.
    schedule_start_pinned: Option<u64>,
    /// Scheduled recording being edited (Swift `scheduleEditingID`).
    schedule_editing_id: Option<Uuid>,
    schedule_time_input: Entity<InputState>,
    region_x_input: Entity<InputState>,
    region_y_input: Entity<InputState>,
    region_w_input: Entity<InputState>,
    region_h_input: Entity<InputState>,
    _schedule_guard: Option<amc_media::PowerAssertionGuard>,
    /// Keeps the display awake and the session unlocked while recording (Swift
    /// `recordingPowerAssertion`): a blanked or locked session stops delivering frames.
    _recording_guard: Option<amc_media::PowerAssertionGuard>,

    // History of captures in this session
    recent_captures: Vec<CompletedCaptureItem>,
    notice: Option<String>,
    _tick_task: Option<Task<()>>,

    // Level meters (Swift `CaptureModeView` System Audio / Microphone meters)
    meters: Option<CaptureMeters>,
    meter_generation: u64,
    system_levels: CaptureAudioLevels,
    mic_levels: CaptureAudioLevels,
    /// When the page last rendered; the meters stop once it's no longer shown.
    last_render: Rc<Cell<Instant>>,
}

/// The inputs the level meters follow: each enabled source and its device.
type MeterKey = (Option<Option<String>>, Option<Option<String>>);

struct CaptureMeters {
    key: MeterKey,
    system: Option<CaptureLevelMonitor>,
    mic: Option<CaptureLevelMonitor>,
}

impl Drop for CaptureView {
    fn drop(&mut self) {
        if let Some(slot) = self.active_session.take()
            && let Ok(mut guard) = slot.lock()
            && let Some(session) = guard.take()
        {
            let _ = session.stop();
        }
    }
}

impl EventEmitter<CaptureEvent> for CaptureView {}

impl CaptureView {
    pub fn new(
        binaries: MediaBinaries,
        settings: CaptureSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let bins_for_probe = binaries.clone();
        let loaded_queue = ScheduledCaptureQueue::load_default();
        let initial_reg = settings.region.unwrap_or(CaptureRegion {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        });
        let schedule_time_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("HH:MM (24h)")
        });
        let region_x_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("X")
                .default_value(initial_reg.x.to_string())
        });
        let region_y_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Y")
                .default_value(initial_reg.y.to_string())
        });
        let region_w_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("W")
                .default_value(initial_reg.width.to_string())
        });
        let region_h_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("H")
                .default_value(initial_reg.height.to_string())
        });
        let has_schedules = !loaded_queue.entries().is_empty();
        let initial_schedule_start =
            has_schedules.then(|| loaded_queue.suggested_start(now_epoch_secs()));
        let mut view = Self {
            binaries,
            caps: CaptureCapabilities::default(),
            selected_backend: None,
            displays: Vec::new(),
            selected_display_idx: 0,
            audio_devices: Vec::new(),
            audio_apps: Vec::new(),
            settings,
            preview_image: None,
            is_refreshing_preview: false,
            is_picking_region: false,
            active_session: None,
            active_output_path: None,
            active_auto_stop_secs: None,
            active_auto_enqueue: false,
            is_recording: false,
            is_stopping: false,
            elapsed_secs: 0.0,
            live_size_bytes: 0,
            schedule_queue: loaded_queue,
            schedule_delay_secs: 300,
            schedule_duration_secs: Some(300),
            schedule_start_pinned: initial_schedule_start,
            schedule_editing_id: None,
            schedule_time_input,
            region_x_input,
            region_y_input,
            region_w_input,
            region_h_input,
            _schedule_guard: has_schedules.then(|| {
                amc_media::PowerAssertionGuard::acquire_display(
                    "Waiting for scheduled screen recording",
                )
            }),
            _recording_guard: None,
            recent_captures: Vec::new(),
            notice: None,
            _tick_task: None,
            meters: None,
            meter_generation: 0,
            system_levels: CaptureAudioLevels::SILENCE,
            mic_levels: CaptureAudioLevels::SILENCE,
            last_render: Rc::new(Cell::new(Instant::now())),
        };

        // Probe capture backends, monitors, and audio sources off the UI thread at launch.
        cx.spawn(async move |this, cx| {
            let (caps, displays, audio_devices) = cx
                .background_executor()
                .spawn(async move {
                    let caps = CaptureCapabilities::discover(&bins_for_probe);
                    let displays = discover_capture_displays(&caps);
                    let audio = discover_audio_devices(&caps);
                    (caps, displays, audio)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.selected_backend = caps.preferred_backend();
                view.caps = caps;
                view.selected_display_idx = displays
                    .iter()
                    .position(|d| d.is_primary)
                    .unwrap_or(0);
                view.displays = displays;
                view.audio_devices = audio_devices;
                cx.notify();
            });
        })
        .detach();

        view.start_monitor_loop(cx);
        view
    }

    pub fn is_recording(&self) -> bool {
        self.is_recording
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.elapsed_secs
    }

    /// Stops the recording from outside the Capture page (title-bar pill).
    pub fn request_stop(&mut self, cx: &mut Context<Self>) {
        self.stop_recording(cx);
        // Let the title bar show "Stopping…" while the container is finalised.
        cx.emit(CaptureEvent::RecordingStateChanged {
            is_recording: self.is_recording,
            elapsed_secs: self.elapsed_secs,
        });
    }

    /// Moves the auto-stop `add_secs` later, or starts one `add_secs` from now when none is
    /// set (Swift `extendAutoStop(by:)`). Only while recording.
    pub fn extend_auto_stop(&mut self, add_secs: u64, cx: &mut Context<Self>) {
        if !self.is_recording || self.is_stopping {
            return;
        }
        let base = self
            .active_auto_stop_secs
            .unwrap_or(self.elapsed_secs.ceil() as u64);
        let next = base.saturating_add(add_secs);
        self.active_auto_stop_secs = Some(next);
        self.notice = Some(format!(
            "Auto-stop updated to {}.",
            format_duration(next as f64)
        ));
        cx.emit(CaptureEvent::RecordingStateChanged {
            is_recording: true,
            elapsed_secs: self.elapsed_secs,
        });
        cx.notify();
    }

    /// Title-bar recording status with elapsed time, Stop and Extend (Swift menu-bar status
    /// item), for use outside the Capture page. Clicking the time opens the Capture page.
    pub fn render_status_pill(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::icons::{AmcIcon, icon};
        let offset = &local_utc_offset_at;
        let remaining = self
            .active_auto_stop_secs
            .map(|limit| (limit as f64 - self.elapsed_secs).max(0.0));
        let label = if self.is_stopping {
            "Stopping…".to_string()
        } else {
            match remaining {
                Some(left) => format!(
                    "REC {} · stops in {}",
                    format_recording_clock(self.elapsed_secs),
                    format_recording_clock(left)
                ),
                None => format!("REC {}", format_recording_clock(self.elapsed_secs)),
            }
        };
        let tooltip = match remaining {
            Some(left) => format!(
                "Screen recording · auto-stop at {} · click to open Capture",
                format_wall_clock_hhmm(now_epoch_secs() + left.ceil() as u64, offset)
            ),
            None => "Screen recording · click to open Capture".to_string(),
        };
        let stopping = self.is_stopping;
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .pl_2()
            .pr_1()
            .py(px(2.0))
            .rounded(design::radius::PILL)
            .bg(design::chip::RED.bg)
            .border(design::HAIRLINE)
            .border_color(design::chip::RED.border)
            .child(
                div()
                    .id("cap-status-open")
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .tooltip(design::tooltip(tooltip))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CaptureEvent::ShowCapturePage)))
                    .child(icon(AmcIcon::RecordCircle, 12.0, rgb(0xef4444)))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(design::chip::RED.fg)
                            .child(label),
                    ),
            )
            .when(!stopping, |el| {
                el.child(
                    div()
                        .id("cap-status-extend")
                        .px_1()
                        .rounded(design::radius::PILL)
                        .cursor_pointer()
                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                        .text_xs()
                        .text_color(design::chip::RED.fg)
                        .tooltip(design::tooltip(
                            "Extend auto-stop by 5 minutes (more options on the Capture page)",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.extend_auto_stop(300, cx)))
                        .child("+5m"),
                )
                .child(
                    div()
                        .id("cap-status-stop")
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(design::radius::PILL)
                        .cursor_pointer()
                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(design::tooltip("Stop recording"))
                        .on_click(cx.listener(|this, _, _, cx| this.request_stop(cx)))
                        .child(icon(AmcIcon::StopCircle, 14.0, rgb(0xf87171))),
                )
            })
            .into_any_element()
    }

    pub fn sync_config(
        &mut self,
        binaries: MediaBinaries,
        settings: CaptureSettings,
        cx: &mut Context<Self>,
    ) {
        let binaries_changed = self.binaries.ffmpeg != binaries.ffmpeg;
        self.binaries = binaries.clone();
        self.settings = settings;
        if binaries_changed || self.selected_backend.is_none() {
            cx.spawn(async move |this, cx| {
                let caps = cx
                    .background_executor()
                    .spawn(async move { CaptureCapabilities::discover(&binaries) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.caps = caps;
                    if view.selected_backend.is_none() {
                        view.selected_backend = view.caps.preferred_backend();
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn emit_settings(&self, cx: &mut Context<Self>) {
        cx.emit(CaptureEvent::SettingsChanged(self.settings.clone()));
    }

    fn resolved_output_dir(&self) -> PathBuf {
        self.settings
            .output_dir
            .clone()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(default_capture_dir)
    }

    fn current_display(&self) -> CaptureDisplay {
        self.displays
            .get(self.selected_display_idx)
            .cloned()
            .unwrap_or(CaptureDisplay {
                id: "focused".into(),
                name: "Primary Display".into(),
                width: 1920,
                height: 1080,
                x: 0,
                y: 0,
                refresh_hz: Some(60.0),
                is_primary: true,
                supports_hdr: false,
            })
    }

    fn default_system_audio_source(&self) -> Option<String> {
        if let Some(custom) = self
            .settings
            .system_audio_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            return Some(custom.to_string());
        }
        if self.selected_backend == Some(CaptureBackend::GpuScreenRecorder) {
            return Some("default_output".to_string());
        }
        self.audio_devices
            .iter()
            .find(|d| d.is_monitor)
            .map(|d| d.id.clone())
    }

    fn apply_manual_region(&mut self, cx: &mut Context<Self>) {
        let x = self.region_x_input.read(cx).value().trim().parse::<i32>();
        let y = self.region_y_input.read(cx).value().trim().parse::<i32>();
        let w = self.region_w_input.read(cx).value().trim().parse::<u32>();
        let h = self.region_h_input.read(cx).value().trim().parse::<u32>();
        match (x, y, w, h) {
            (Ok(x), Ok(y), Ok(width), Ok(height)) => {
                let lock = self.settings.region_aspect_lock;
                let reg = CaptureRegion { x, y, width, height }
                    .normalized()
                    .fitted_to_aspect(lock);
                if reg.is_valid() {
                    self.settings.region_mode = true;
                    self.settings.region = Some(reg);
                    self.notice = Some(if lock == CaptureAspectLock::Free {
                        format!("Manual region set: {}", reg.display())
                    } else {
                        format!("Manual region set to {}: {}", lock.label(), reg.display())
                    });
                    self.emit_settings(cx);
                    self.refresh_preview(cx);
                } else {
                    self.notice = Some("Region width and height must be at least 16px.".into());
                }
            }
            _ => {
                self.notice = Some("Enter valid integers for X, Y, Width, and Height.".into());
            }
        }
        cx.notify();
    }

    fn apply_wall_clock_schedule(&mut self, cx: &mut Context<Self>) {
        let raw = self.schedule_time_input.read(cx).value().trim().to_string();
        let now = now_epoch_secs();
        let offset = &local_utc_offset_at;
        if let Some(delay) = parse_wall_clock_hhmm_to_delay_secs(&raw, now, offset) {
            self.schedule_start_pinned = Some(now + delay);
            self.notice = Some(format!(
                "Start time set to {raw} (in {}).",
                format_duration(delay as f64)
            ));
        } else {
            self.notice = Some("Enter a valid 24-hour wall-clock time like 14:30 or 22:00.".into());
        }
        cx.notify();
    }

    pub fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let bins = self.binaries.clone();
        cx.spawn(async move |this, cx| {
            let (caps, displays, audio, apps) = cx
                .background_executor()
                .spawn(async move {
                    let caps = CaptureCapabilities::discover(&bins);
                    let displays = discover_capture_displays(&caps);
                    let audio = discover_audio_devices(&caps);
                    let apps = discover_audio_apps(&caps);
                    (caps, displays, audio, apps)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.caps = caps;
                let available = view.caps.available_backends();
                if view
                    .selected_backend
                    .is_none_or(|b| !available.contains(&b))
                {
                    view.selected_backend = view.caps.preferred_backend();
                }
                view.displays = displays;
                if view.selected_display_idx >= view.displays.len() {
                    view.selected_display_idx = view
                        .displays
                        .iter()
                        .position(|d| d.is_primary)
                        .unwrap_or(0);
                }
                view.audio_devices = audio;
                view.audio_apps = apps;
                view.notice = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-lists the applications playing sound.
    fn refresh_audio_apps(&mut self, cx: &mut Context<Self>) {
        let caps = self.caps.clone();
        cx.spawn(async move |this, cx| {
            let apps = cx
                .background_executor()
                .spawn(async move { discover_audio_apps(&caps) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.audio_apps = apps;
                cx.notify();
            });
        })
        .detach();
    }

    /// Adds or removes an application from "Exclude Sound".
    fn toggle_excluded_audio_app(&mut self, app: String, cx: &mut Context<Self>) {
        let excluded = &mut self.settings.excluded_audio_apps;
        if let Some(index) = excluded.iter().position(|a| a.eq_ignore_ascii_case(&app)) {
            excluded.remove(index);
        } else {
            excluded.push(app);
        }
        self.emit_settings(cx);
        cx.notify();
    }

    /// Starts, restarts or stops the level meters to follow the enabled audio sources. Only
    /// enabled sources are metered, so the microphone isn't opened unless it will be recorded.
    fn ensure_meters(&mut self, cx: &mut Context<Self>) {
        let key: MeterKey = (
            self.settings
                .include_system_audio
                .then(|| self.settings.system_audio_device_id.clone()),
            self.settings
                .include_microphone
                .then(|| self.settings.microphone_device_id.clone()),
        );
        if self.meters.as_ref().is_some_and(|meters| meters.key == key) {
            return;
        }
        self.meters = None;
        self.meter_generation = self.meter_generation.wrapping_add(1);
        self.system_levels = CaptureAudioLevels::SILENCE;
        self.mic_levels = CaptureAudioLevels::SILENCE;
        if key == (None, None) || !self.meters_available() {
            return;
        }
        let start = |source, device: &Option<Option<String>>| {
            device.as_ref().and_then(|device| {
                CaptureLevelMonitor::start(&self.caps, source, device.as_deref())
                    .map_err(|err| tracing::debug!("capture level meter: {err}"))
                    .ok()
            })
        };
        let system = start(CaptureMeterSource::SystemAudio, &key.0);
        let mic = start(CaptureMeterSource::Microphone, &key.1);
        self.meters = Some(CaptureMeters { key, system, mic });

        let generation = self.meter_generation;
        let last_render = self.last_render.clone();
        cx.spawn(async move |this, cx| {
            let mut last_notify = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let keep = this
                    .update(cx, |view, cx| {
                        if view.meter_generation != generation {
                            return false;
                        }
                        // A redraw asked for over a second ago never came: the page is hidden.
                        if last_notify.saturating_duration_since(last_render.get())
                            > Duration::from_secs(1)
                        {
                            view.meters = None;
                            view.meter_generation = view.meter_generation.wrapping_add(1);
                            return false;
                        }
                        let Some(meters) = &view.meters else {
                            return false;
                        };
                        let read = |monitor: &Option<CaptureLevelMonitor>| {
                            monitor.as_ref().map_or(CaptureAudioLevels::SILENCE, |m| m.levels())
                        };
                        let (system, mic) = (read(&meters.system), read(&meters.mic));
                        let changed = system != view.system_levels || mic != view.mic_levels;
                        view.system_levels = system;
                        view.mic_levels = mic;
                        if changed || last_notify.elapsed() > Duration::from_millis(400) {
                            last_notify = Instant::now();
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn meters_available(&self) -> bool {
        capture_meter_command(&self.caps, CaptureMeterSource::SystemAudio, None).is_some()
    }

    pub fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        if self.is_refreshing_preview || !self.caps.can_preview() {
            return;
        }
        self.is_refreshing_preview = true;
        let caps = self.caps.clone();
        let display = self.current_display();
        let region = self.settings.region_mode.then_some(self.settings.region).flatten();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    capture_preview_png(&caps, &display, region)
                        .ok()
                        .and_then(|png| png_bytes_to_render_image(&png))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.is_refreshing_preview = false;
                if let Some(img) = res {
                    view.preview_image = Some(img);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_region(&mut self, cx: &mut Context<Self>) {
        if self.is_picking_region || self.is_recording {
            return;
        }
        if !self.caps.can_pick_region() {
            self.notice = Some(
                "Interactive region selection requires `slurp` on Wayland. Use the quick region presets below instead.".into(),
            );
            cx.notify();
            return;
        }
        self.is_picking_region = true;
        self.notice = Some("Drag on your desktop to select a capture region (Esc to cancel)…".into());
        let caps = self.caps.clone();
        let lock = self.settings.region_aspect_lock;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    pick_region_interactive(&caps, lock.ratio())
                        .map(|region| region.fitted_to_aspect(lock))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.is_picking_region = false;
                match result {
                    Ok(region) => {
                        view.settings.region_mode = true;
                        view.settings.region = Some(region);
                        view.notice = Some(format!("Selected region: {}", region.display()));
                        view.emit_settings(cx);
                        view.refresh_preview(cx);
                    }
                    Err(amc_media::CaptureError::Cancelled) => {
                        view.notice = None;
                    }
                    Err(e) => {
                        view.notice = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_quick_region(&mut self, width: u32, height: u32, cx: &mut Context<Self>) {
        let disp = self.current_display();
        let clamped_w = width.min(disp.width.max(64));
        let clamped_h = height.min(disp.height.max(64));
        let x = disp.x + ((disp.width.saturating_sub(clamped_w)) / 2) as i32;
        let y = disp.y + ((disp.height.saturating_sub(clamped_h)) / 2) as i32;
        let region = CaptureRegion {
            x: x.max(0),
            y: y.max(0),
            width: clamped_w,
            height: clamped_h,
        }
        .fitted_to_aspect(self.settings.region_aspect_lock);
        self.settings.region_mode = true;
        self.settings.region = Some(region);
        self.emit_settings(cx);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Locks the region to an aspect ratio (Swift region overlay menu) and fits the current
    /// region to it.
    fn set_region_aspect_lock(&mut self, lock: CaptureAspectLock, cx: &mut Context<Self>) {
        self.settings.region_aspect_lock = lock;
        if let Some(region) = self.settings.region.filter(|_| self.settings.region_mode) {
            let fitted = region.fitted_to_aspect(lock);
            if fitted != region {
                self.settings.region = Some(fitted);
                self.notice = Some(format!(
                    "Region fitted to {}: {}",
                    lock.label(),
                    fitted.display()
                ));
                self.refresh_preview(cx);
            }
        }
        self.emit_settings(cx);
        cx.notify();
    }

    fn pick_output_folder(&mut self, cx: &mut Context<Self>) {
        let current = self.resolved_output_dir();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Choose Screen Capture Output Folder")
                        .set_directory(&current)
                        .pick_folder()
                })
                .await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.settings.output_dir = Some(dir);
                    view.emit_settings(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn take_screenshot(&mut self, cx: &mut Context<Self>) {
        let caps = self.caps.clone();
        let display = self.current_display();
        let region = self.settings.region_mode.then_some(self.settings.region).flatten();
        let out_path = generate_screenshot_output_path(&self.resolved_output_dir());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let path = take_screenshot_to_file(&caps, &display, region, &out_path)?;
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let thumb = std::fs::read(&path)
                        .ok()
                        .and_then(|bytes| png_bytes_to_render_image(&bytes));
                    Ok::<_, amc_media::CaptureError>((path, size, thumb))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok((path, size_bytes, thumb)) => {
                        if let Some(img) = thumb.clone() {
                            view.preview_image = Some(img);
                        }
                        view.notice = Some(format!("Screenshot saved → {}", path.display()));
                        view.recent_captures.insert(
                            0,
                            CompletedCaptureItem {
                                id: Uuid::new_v4(),
                                path,
                                duration_secs: None,
                                size_bytes,
                                is_screenshot: true,
                                preview_thumb: thumb,
                            },
                        );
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

    fn start_recording(&mut self, auto_stop_override: Option<u64>, cx: &mut Context<Self>) {
        self.start_recording_with_override(auto_stop_override.map(Some), None, None, cx);
    }

    fn start_recording_with_override(
        &mut self,
        auto_stop_override: Option<Option<u64>>,
        settings_override: Option<CaptureSettings>,
        display_id_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.is_recording || self.is_stopping {
            return;
        }
        let Some(backend) = self.selected_backend else {
            self.notice = Some(
                "No screen capture backend detected. Install `gpu-screen-recorder`, `wl-screenrec`, `wf-recorder`, or `ffmpeg`.".into(),
            );
            cx.notify();
            return;
        };

        let effective_settings = settings_override.unwrap_or_else(|| self.settings.clone());
        let display = display_id_override
            .as_deref()
            .and_then(|id| self.displays.iter().find(|d| d.id == id).cloned())
            .unwrap_or_else(|| self.current_display());
        let out_dir = effective_settings
            .output_dir
            .clone()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(default_capture_dir);
        let output_path = generate_capture_output_path(&out_dir, effective_settings.preset);
        let sys_audio = effective_settings
            .system_audio_device_id
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| self.default_system_audio_source());
        let request = CaptureRequest {
            backend,
            display,
            settings: effective_settings.clone(),
            output_path: output_path.clone(),
            system_audio_source: sys_audio,
        };

        match ScreenCaptureSession::start(&self.caps, &request) {
            Ok(session) => {
                self._recording_guard =
                    Some(amc_media::PowerAssertionGuard::acquire_display("Screen recording"));
                self.active_session = Some(Arc::new(Mutex::new(Some(session))));
                self.active_output_path = Some(output_path);
                self.active_auto_stop_secs = match auto_stop_override {
                    Some(explicit) => explicit,
                    None => effective_settings.auto_stop_seconds,
                };
                self.active_auto_enqueue = effective_settings.auto_enqueue;
                self.is_recording = true;
                self.is_stopping = false;
                self.elapsed_secs = 0.0;
                self.live_size_bytes = 0;
                self.notice = None;
                cx.emit(CaptureEvent::RecordingStateChanged {
                    is_recording: true,
                    elapsed_secs: 0.0,
                });
                cx.notify();
            }
            Err(err) => {
                self.notice = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if !self.is_recording || self.is_stopping {
            return;
        }
        let Some(slot) = self.active_session.take() else {
            self.is_recording = false;
            self._recording_guard = None;
            cx.notify();
            return;
        };
        self.is_stopping = true;
        self.notice = Some("Finalizing recording container…".into());
        let auto_enqueue = self.active_auto_enqueue;
        let thumb = self.preview_image.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let maybe_session = slot.lock().ok().and_then(|mut g| g.take());
                    match maybe_session {
                        Some(session) => session.stop(),
                        None => Err(amc_media::CaptureError::ProcessFailed(
                            "Recording session already ended.".into(),
                        )),
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.is_recording = false;
                view.is_stopping = false;
                view._recording_guard = None;
                view.active_output_path = None;
                view.active_auto_stop_secs = None;
                cx.emit(CaptureEvent::RecordingStateChanged {
                    is_recording: false,
                    elapsed_secs: 0.0,
                });
                match res {
                    Ok(completed) => {
                        let out_path = completed.output_path.clone();
                        view.notice = Some(format!(
                            "Saved {} ({}, {})",
                            out_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("recording"),
                            format_duration(completed.duration_secs),
                            format_bytes(completed.size_bytes)
                        ));
                        view.recent_captures.insert(
                            0,
                            CompletedCaptureItem {
                                id: Uuid::new_v4(),
                                path: out_path.clone(),
                                duration_secs: Some(completed.duration_secs),
                                size_bytes: completed.size_bytes,
                                is_screenshot: false,
                                preview_thumb: thumb,
                            },
                        );
                        if auto_enqueue {
                            cx.emit(CaptureEvent::EnqueueRecording(out_path));
                        }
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

    /// Start of the recording the schedule form would save.
    fn schedule_form_start(&self, now: u64) -> u64 {
        match self.schedule_start_pinned {
            // Never in the past: the next whole minute at the earliest (Swift's picker bound).
            Some(pinned) => pinned.max(minute_start(now) + 60),
            None => now + self.schedule_delay_secs,
        }
    }

    /// Start and length from the schedule form, under the edited entry's id so the overlap
    /// check ignores the entry itself.
    fn schedule_form_times(&self, now: u64) -> ScheduledCapture {
        let mut entry = ScheduledCapture::new(
            self.schedule_form_start(now),
            self.schedule_duration_secs,
            "Preview",
        );
        if let Some(id) = self.schedule_editing_id {
            entry.id = id;
        }
        entry
    }

    /// Fills the schedule form from a queued recording (Swift `openScheduleForm(for:)`).
    fn edit_scheduled_capture(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(entry) = self.schedule_queue.entries().iter().find(|e| e.id == id) else {
            return;
        };
        let starts = format_wall_clock_with_day(
            entry.start_epoch_secs,
            now_epoch_secs(),
            &local_utc_offset_at,
        );
        self.schedule_start_pinned = Some(entry.start_epoch_secs);
        self.schedule_duration_secs = entry.duration_secs;
        self.schedule_editing_id = Some(id);
        self.notice = Some(format!(
            "Editing the recording starting {starts}: change Start or Duration, then Save."
        ));
        cx.notify();
    }

    /// Leaves edit mode; a new recording defaults to the slot after the queued ones.
    fn reset_schedule_form(&mut self) {
        self.schedule_editing_id = None;
        self.schedule_start_pinned = (!self.schedule_queue.entries().is_empty())
            .then(|| self.schedule_queue.suggested_start(now_epoch_secs()));
    }

    fn schedule_capture(&mut self, cx: &mut Context<Self>) {
        let now = now_epoch_secs();
        let start = self.schedule_form_start(now);
        let edited = self
            .schedule_editing_id
            .and_then(|id| self.schedule_queue.entries().iter().find(|e| e.id == id))
            .cloned();
        let is_edit = edited.is_some();
        // Editing changes only the times; the entry keeps its settings snapshot.
        let entry = match edited {
            Some(mut entry) => {
                entry.start_epoch_secs = start;
                entry.duration_secs = self.schedule_duration_secs;
                entry
            }
            None => {
                let disp = self.current_display();
                let label = format!("{} ({})", self.settings.preset.short_label(), disp.id);
                ScheduledCapture::with_snapshot(
                    start,
                    self.schedule_duration_secs,
                    label,
                    self.settings.clone(),
                    Some(disp.id),
                )
            }
        };
        let stops_at = entry.end_epoch_secs();
        if self.schedule_queue.save(entry) {
            self.schedule_queue.save_default();
            if self._schedule_guard.is_none() {
                self._schedule_guard = Some(amc_media::PowerAssertionGuard::acquire_display(
                    "Waiting for scheduled screen recording",
                ));
            }
            self.reset_schedule_form();
            let offset = &local_utc_offset_at;
            let stop_text = stops_at
                .map(|end| format!(", stops at {}", format_wall_clock_hhmm(end, offset)))
                .unwrap_or_default();
            let starts = format_wall_clock_with_day(start, now, offset);
            self.notice = Some(if is_edit {
                format!("Updated scheduled recording: starts {starts}{stop_text}.")
            } else {
                format!(
                    "Scheduled recording: starts {starts} (in {}){stop_text}.",
                    format_duration(start.saturating_sub(now) as f64)
                )
            });
        } else {
            self.notice = Some(
                "Schedule conflict: overlaps with an existing scheduled recording.".into(),
            );
        }
        cx.notify();
    }

    fn start_monitor_loop(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;

                let tick = this.update(cx, |view, cx| {
                    let now = now_epoch_secs();
                    if view.is_recording && !view.is_stopping {
                        let poll_status = view.active_session.clone().and_then(|slot| {
                            let mut guard = slot.lock().ok()?;
                            let session = guard.as_mut()?;
                            let elapsed = session.elapsed_secs();
                            let size = session.output_size_bytes();
                            let exited = !session.is_running().unwrap_or(false);
                            Some((elapsed, size, exited))
                        });
                        if let Some((elapsed, size, exited)) = poll_status {
                            view.elapsed_secs = elapsed;
                            view.live_size_bytes = size;
                            let hit_limit = view
                                .active_auto_stop_secs
                                .is_some_and(|limit| view.elapsed_secs >= limit as f64);

                            cx.emit(CaptureEvent::RecordingStateChanged {
                                is_recording: true,
                                elapsed_secs: view.elapsed_secs,
                            });
                            cx.notify();

                            if exited || hit_limit {
                                view.stop_recording(cx);
                            }
                        }
                    } else if !view.is_recording
                        && !view.is_stopping
                        && !view.schedule_queue.entries().is_empty()
                    {
                        if let Some(due) = view.schedule_queue.take_due(now) {
                            view.schedule_queue.save_default();
                            if view.schedule_editing_id == Some(due.id) {
                                view.reset_schedule_form();
                            }
                            // Stop at the planned end, however late the start (Swift
                            // `fireScheduledRecording`).
                            let auto_stop = due.auto_stop_after_start(now);
                            view.start_recording_with_override(
                                Some(auto_stop),
                                due.settings_snapshot,
                                due.display_id,
                                cx,
                            );
                            // Released only after the recording took its own display
                            // assertion, so the display can't sleep in between.
                            if view.schedule_queue.entries().is_empty() {
                                view._schedule_guard = None;
                            }
                        } else {
                            // Refresh countdown labels
                            cx.notify();
                        }
                    } else if view.schedule_queue.entries().is_empty() && view._schedule_guard.is_some() {
                        view._schedule_guard = None;
                    }
                });

                if tick.is_err() {
                    break;
                }
            }
        });
        self._tick_task = Some(task);
    }
}

/// What "Show in Folder" reveals for the captures saved this session: the file itself when
/// there is one, their shared folder when there are several (Swift selects them all in Finder,
/// which Linux file managers can't do portably).
fn session_reveal_target(paths: &[PathBuf]) -> Option<PathBuf> {
    match paths {
        [] => None,
        [only] => Some(only.clone()),
        [first, rest @ ..] => {
            let folder = first.parent()?;
            rest.iter()
                .all(|p| p.parent() == Some(folder))
                .then(|| folder.to_path_buf())
                .or_else(|| Some(first.clone()))
        }
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Render for CaptureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;
        self.last_render.set(Instant::now());
        self.ensure_meters(cx);

        let backends = self.caps.available_backends();
        let output_dir_str = self.resolved_output_dir().display().to_string();
        let output_dir_for_open = self.resolved_output_dir();
        let mics: Vec<CaptureAudioDevice> = self
            .audio_devices
            .iter()
            .filter(|d| !d.is_monitor)
            .cloned()
            .collect();
        let monitors: Vec<CaptureAudioDevice> = self
            .audio_devices
            .iter()
            .filter(|d| d.is_monitor)
            .cloned()
            .collect();
        let backend_warnings: Vec<String> = self
            .selected_backend
            .map(|backend| {
                CaptureRequest {
                    backend,
                    display: self.current_display(),
                    settings: self.settings.clone(),
                    output_path: PathBuf::new(),
                    system_audio_source: self.default_system_audio_source(),
                }
                .backend_warnings()
            })
            .unwrap_or_default();
        let now = now_epoch_secs();
        let busy = self.is_recording || self.is_stopping;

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
                                            .child("Screen Capture"),
                                    )
                                    .child({
                                        let (tint, label) = match self.selected_backend {
                                            Some(b) => (design::chip::GREEN, b.label().to_string()),
                                            None => (
                                                design::chip::RED,
                                                "No capture backend found".to_string(),
                                            ),
                                        };
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::PILL)
                                            .bg(tint.bg)
                                            .border(design::HAIRLINE)
                                            .border_color(tint.border)
                                            .text_xs()
                                            .text_color(tint.fg)
                                            .child(label)
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(self.settings.preset.detail()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("cap-refresh-devs")
                                    .ghost()
                                    .small()
                                    .disabled(busy)
                                    .label("Refresh Devices")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_devices(cx);
                                    })),
                            )
                            .child(
                                Button::new("cap-screenshot")
                                    .outline()
                                    .small()
                                    .disabled(!self.caps.can_preview())
                                    .label("📸 Screenshot")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.take_screenshot(cx);
                                    })),
                            )
                            .child(
                                Button::new("cap-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(CaptureEvent::Close);
                                    })),
                            ),
                    ),
            )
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
            // ── SCROLLABLE WORKSPACE ──────────────────────────────────────────
            .child(
                div()
                    .id("capture-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // ── PREVIEW + RECORD CONTROL BAR ──────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(if self.is_recording {
                                design::ring::DANGER
                            } else {
                                design::ring::DEFAULT
                            })
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                // Live Preview box
                                div()
                                    .w_full()
                                    .h(px(230.0))
                                    .rounded(design::radius::MD)
                                    .bg(design::surface::WELL)
                                    .border(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .shadow(design::shadow::well_inset())
                                    .overflow_hidden()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when_some(self.preview_image.clone(), |el, img_handle| {
                                        el.child(
                                            img(img_handle)
                                                .size_full()
                                                .object_fit(ObjectFit::Contain),
                                        )
                                    })
                                    .when(self.preview_image.is_none(), |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(format!(
                                                            "Target: {}{}",
                                                            self.current_display().summary(),
                                                            self.settings
                                                                .region_mode
                                                                .then_some(self.settings.region)
                                                                .flatten()
                                                                .map(|r| format!("  ·  Region {}", r.display()))
                                                                .unwrap_or_default()
                                                        )),
                                                )
                                                .when(self.caps.can_preview(), |el| {
                                                    el.child(
                                                        Button::new("cap-load-preview")
                                                            .outline()
                                                            .xsmall()
                                                            .disabled(self.is_refreshing_preview)
                                                            .label(if self.is_refreshing_preview {
                                                                "Capturing Preview…"
                                                            } else {
                                                                "Capture Live Preview Snapshot"
                                                            })
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.refresh_preview(cx);
                                                            })),
                                                    )
                                                }),
                                        )
                                    })
                                    // Live REC HUD pill
                                    .when(self.is_recording, |el| {
                                        let limit_str = self
                                            .active_auto_stop_secs
                                            .map(|l| format!(" / {}", format_duration(l as f64)))
                                            .unwrap_or_default();
                                        el.child(
                                            div()
                                                .absolute()
                                                .top_2()
                                                .left_2()
                                                .px_3()
                                                .py_1()
                                                .rounded(px(999.0))
                                                .bg(rgba(0xdc2626ee))
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xffffff))
                                                .child(format!(
                                                    "● REC  {}{limit_str}  ·  {}",
                                                    format_duration(self.elapsed_secs),
                                                    format_bytes(self.live_size_bytes)
                                                )),
                                        )
                                    })
                                    .when(self.is_recording && self.settings.preset.is_growing(), |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top_2()
                                                .right_2()
                                                .px_2()
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .bg(rgba(0x000000bb))
                                                .text_xs()
                                                .text_color(rgb(0x86efac))
                                                .child("Growing .mov (Edit-while-recording)"),
                                        )
                                    }),
                            )
                            // Primary action bar
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(if self.is_recording {
                                                Button::new("cap-stop-btn")
                                                    .danger()
                                                    .small()
                                                    .disabled(self.is_stopping)
                                                    .label(if self.is_stopping {
                                                        "Finalizing…"
                                                    } else {
                                                        "■ Stop Recording"
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.stop_recording(cx);
                                                    }))
                                            } else {
                                                Button::new("cap-start-btn")
                                                    .primary()
                                                    .small()
                                                    .disabled(self.selected_backend.is_none())
                                                    .label("● Start Recording")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_recording(None, cx);
                                                    }))
                                            })
                                            .when(self.caps.can_preview(), |el| {
                                                el.child(
                                                    Button::new("cap-refresh-preview-btn")
                                                        .ghost()
                                                        .small()
                                                        .disabled(self.is_refreshing_preview)
                                                        .label("Refresh Preview")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.refresh_preview(cx);
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when(self.is_recording, |el| {
                                                let file_label = self
                                                    .active_output_path
                                                    .as_ref()
                                                    .and_then(|p| p.file_name())
                                                    .and_then(|n| n.to_str())
                                                    .unwrap_or("recording");
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0xfca5a5))
                                                        .child(format!("Writing {file_label}")),
                                                )
                                            })
                                            .when(!self.is_recording, |el| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(format!(
                                                            "{} · {} · {}",
                                                            self.settings.preset.short_label(),
                                                            self.settings.frame_rate.label(),
                                                            if self.settings.preset.is_cfr() {
                                                                "CFR"
                                                            } else {
                                                                "VFR"
                                                            }
                                                        )),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    // ── SOURCE, REGION & ENCODING SETTINGS ────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            // Backend selector (when multiple installed)
                            .when(backends.len() > 1, |el| {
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
                                                .child("Backend:"),
                                        )
                                        .children(backends.into_iter().map(|b| {
                                            let active = self.selected_backend == Some(b);
                                            let btn = Button::new(SharedString::from(format!(
                                                "cback-{b:?}"
                                            )))
                                            .xsmall()
                                            .disabled(busy)
                                            .label(b.label());
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_backend = Some(b);
                                                cx.notify();
                                            }))
                                        })),
                                )
                            })
                            // Display selector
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
                                            .child("Display:"),
                                    )
                                    .children(self.displays.iter().enumerate().map(|(idx, d)| {
                                        let active = self.selected_display_idx == idx
                                            && !self.settings.region_mode;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cdisp-{idx}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(d.summary());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.selected_display_idx = idx;
                                            this.settings.region_mode = false;
                                            this.emit_settings(cx);
                                            this.refresh_preview(cx);
                                            cx.notify();
                                        }))
                                    })),
                            )
                            // Region capture row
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
                                            .child("Region Capture:"),
                                    )
                                    .child({
                                        let active = !self.settings.region_mode;
                                        let btn = Button::new("creg-full")
                                            .xsmall()
                                            .disabled(busy)
                                            .label("Full Display");
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.region_mode = false;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })
                                    .child(
                                        Button::new("creg-pick")
                                            .outline()
                                            .xsmall()
                                            .disabled(busy || self.is_picking_region)
                                            .label(if self.is_picking_region {
                                                "Selecting…"
                                            } else {
                                                "✛ Select Region…"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_region(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("creg-1080")
                                            .ghost()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("1920×1080")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_quick_region(1920, 1080, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("creg-720")
                                            .ghost()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("1280×720")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_quick_region(1280, 720, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("creg-vert")
                                            .ghost()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("1080×1920")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_quick_region(1080, 1920, cx);
                                            })),
                                    )
                                    .when_some(
                                        self.settings
                                            .region_mode
                                            .then_some(self.settings.region)
                                            .flatten(),
                                        |el, r| {
                                            el.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(px(6.0))
                                                    .bg(rgba(0x3b82f628))
                                                    .text_xs()
                                                    .text_color(rgb(0x93c5fd))
                                                    .child(r.display()),
                                            )
                                        },
                                    ),
                            )
                            // Region aspect-ratio lock (Swift region overlay aspect-ratio menu)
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
                                            .child("Aspect Lock:"),
                                    )
                                    .children(CaptureAspectLock::ALL.iter().copied().map(|lock| {
                                        let active = self.settings.region_aspect_lock == lock;
                                        let btn = Button::new(SharedString::from(format!(
                                            "creg-aspect-{lock:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(lock.label())
                                        .tooltip(if lock == CaptureAspectLock::Free {
                                            "Select regions of any shape"
                                        } else {
                                            "Lock the region to this aspect ratio (selection, presets and manual region)"
                                        });
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_region_aspect_lock(lock, cx);
                                        }))
                                    })),
                            )
                            // Manual Region Coordinates (X / Y / W / H — works on macOS, X11, and Wayland)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .w(px(105.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Manual Region:"),
                                    )
                                    .child(div().text_xs().text_color(theme_muted).child("X"))
                                    .child(div().w(px(62.0)).child(Input::new(&self.region_x_input).xsmall()))
                                    .child(div().text_xs().text_color(theme_muted).child("Y"))
                                    .child(div().w(px(62.0)).child(Input::new(&self.region_y_input).xsmall()))
                                    .child(div().text_xs().text_color(theme_muted).child("W"))
                                    .child(div().w(px(68.0)).child(Input::new(&self.region_w_input).xsmall()))
                                    .child(div().text_xs().text_color(theme_muted).child("H"))
                                    .child(div().w(px(68.0)).child(Input::new(&self.region_h_input).xsmall()))
                                    .child(
                                        Button::new("creg-apply-manual")
                                            .outline()
                                            .xsmall()
                                            .disabled(busy)
                                            .label("Apply Region")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.apply_manual_region(cx);
                                            })),
                                    ),
                            )
                            // Preset selector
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
                                            .child("Preset:"),
                                    )
                                    .children(CapturePreset::ALL.iter().copied().map(|p| {
                                        let active = self.settings.preset == p;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cap-preset-{p:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(p.short_label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.preset = p;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })),
                            )
                            // Frame Rate + Quality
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
                                            .child("Frame Rate:"),
                                    )
                                    .children(CaptureFrameRate::ALL.iter().copied().map(|f| {
                                        let active = self.settings.frame_rate == f;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cap-fps-{f:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(f.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.frame_rate = f;
                                            this.emit_settings(cx);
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
                                            .w(px(105.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Quality:"),
                                    )
                                    .children(CaptureQuality::ALL.iter().copied().map(|q| {
                                        let active = self.settings.quality == q;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cap-qual-{q:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(q.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.quality = q;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })),
                            )
                            // Color Space (SDR / HDR10 PQ / HDR HLG) & Audio Codec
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
                                            .child("Color Space:"),
                                    )
                                    .children(CaptureColorSpace::ALL.iter().copied().map(|cs| {
                                        let active = self.settings.color_space == cs;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cap-cs-{cs:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(cs.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.color_space = cs;
                                            this.emit_settings(cx);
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
                                            .w(px(105.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Audio Codec:"),
                                    )
                                    .children(CaptureAudioCodec::ALL.iter().copied().map(|ac| {
                                        let active = self.settings.audio_codec == ac;
                                        let btn = Button::new(SharedString::from(format!(
                                            "cap-ac-{ac:?}"
                                        )))
                                        .xsmall()
                                        .disabled(busy)
                                        .label(ac.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.settings.audio_codec = ac;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })),
                            )
                            .when(!backend_warnings.is_empty(), |el| {
                                el.child(
                                    div()
                                        .w_full()
                                        .px_3()
                                        .py_2()
                                        .rounded(design::radius::MD)
                                        .bg(design::banner::WARNING.bg)
                                        .border(design::HAIRLINE)
                                        .border_color(design::banner::WARNING.border)
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(backend_warnings.into_iter().map(|w| {
                                            div()
                                                .text_xs()
                                                .text_color(design::banner::WARNING.fg)
                                                .child(format!("⚠ {w}"))
                                        })),
                                )
                            })
                            // Audio & Options toggles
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
                                            .child("Audio & Cursor:"),
                                    )
                                    .child({
                                        let on = self.settings.include_system_audio;
                                        let btn = Button::new("cap-sys-audio")
                                            .xsmall()
                                            .disabled(busy)
                                            .label(if on {
                                                "☑ System Audio"
                                            } else {
                                                "☐ System Audio"
                                            });
                                        let btn = if on { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.include_system_audio =
                                                !this.settings.include_system_audio;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let on = self.settings.include_microphone;
                                        let btn = Button::new("cap-mic")
                                            .xsmall()
                                            .disabled(busy)
                                            .label(if on {
                                                "☑ Microphone"
                                            } else {
                                                "☐ Microphone"
                                            });
                                        let btn = if on { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.include_microphone =
                                                !this.settings.include_microphone;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let on = self.settings.hide_cursor;
                                        let btn = Button::new("cap-hide-cursor")
                                            .xsmall()
                                            .disabled(busy)
                                            .label(if on {
                                                "☑ Hide Cursor"
                                            } else {
                                                "☐ Hide Cursor"
                                            });
                                        let btn = if on { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.hide_cursor = !this.settings.hide_cursor;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let on = self.settings.auto_enqueue;
                                        let btn = Button::new("cap-auto-enqueue")
                                            .xsmall()
                                            .label(if on {
                                                "☑ Auto-Add to Queue"
                                            } else {
                                                "☐ Auto-Add to Queue"
                                            });
                                        let btn = if on { btn.outline() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.settings.auto_enqueue =
                                                !this.settings.auto_enqueue;
                                            this.emit_settings(cx);
                                            cx.notify();
                                        }))
                                    }),
                            )
                            // Level meters (Swift `CaptureModeView`): sample peaks of the
                            // enabled sources; a source that's off is dimmed.
                            .when(self.meters_available(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_4()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Levels:"),
                                        )
                                        .child(capture_level_meter(
                                            "System Audio",
                                            self.system_levels,
                                            self.settings.include_system_audio,
                                            theme_muted,
                                        ))
                                        .child(capture_level_meter(
                                            "Microphone",
                                            self.mic_levels,
                                            self.settings.include_microphone,
                                            theme_muted,
                                        )),
                                )
                            })
                            // System audio monitor selector when enabled
                            .when(self.settings.include_system_audio && !monitors.is_empty(), |el| {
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
                                                .child("System Audio:"),
                                        )
                                        .child({
                                            let active = self.settings.system_audio_device_id.is_none();
                                            let btn = Button::new("cap-sys-default")
                                                .xsmall()
                                                .disabled(busy)
                                                .label("Default Output");
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.system_audio_device_id = None;
                                                this.emit_settings(cx);
                                                cx.notify();
                                            }))
                                        })
                                        .children(monitors.into_iter().enumerate().map(|(i, m)| {
                                            let active = self.settings.system_audio_device_id.as_deref()
                                                == Some(m.id.as_str());
                                            let dev_id = m.id.clone();
                                            let btn = Button::new(SharedString::from(format!(
                                                "cap-sys-{i}"
                                            )))
                                            .xsmall()
                                            .disabled(busy)
                                            .label(m.label);
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.system_audio_device_id =
                                                    Some(dev_id.clone());
                                                this.emit_settings(cx);
                                                cx.notify();
                                            }))
                                        })),
                                )
                            })
                            // Swift "Hide and Exclude Sound", audio only: GPU Screen Recorder
                            // records every other app's sound (it can't hide windows).
                            .when(
                                self.settings.include_system_audio
                                    && self.selected_backend == Some(CaptureBackend::GpuScreenRecorder),
                                |el| {
                                    let excluded = self.settings.excluded_audio_apps.clone();
                                    let mut apps = self.audio_apps.clone();
                                    for app in &excluded {
                                        if !apps.iter().any(|a| a.eq_ignore_ascii_case(app)) {
                                            apps.push(app.clone());
                                        }
                                    }
                                    apps.sort_by_key(|a| a.to_lowercase());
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
                                                    .child("Exclude Sound:"),
                                            )
                                            .when(apps.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child("No apps are playing sound. Start playback, then refresh."),
                                                )
                                            })
                                            .children(apps.into_iter().enumerate().map(|(i, app)| {
                                                let on = excluded.iter().any(|a| a.eq_ignore_ascii_case(&app));
                                                let btn = Button::new(SharedString::from(format!("cap-excl-{i}")))
                                                    .xsmall()
                                                    .disabled(busy)
                                                    .label(if on {
                                                        format!("☑ {app}")
                                                    } else {
                                                        format!("☐ {app}")
                                                    });
                                                let btn = if on { btn.warning() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_excluded_audio_app(app.clone(), cx);
                                                }))
                                            }))
                                            .child(
                                                Button::new("cap-excl-refresh")
                                                    .xsmall()
                                                    .ghost()
                                                    .disabled(busy)
                                                    .label("Refresh")
                                                    .tooltip("List the apps playing sound now")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.refresh_audio_apps(cx);
                                                    })),
                                            )
                                            .when(!excluded.is_empty(), |row| {
                                                row.child(
                                                    Button::new("cap-excl-clear")
                                                        .xsmall()
                                                        .ghost()
                                                        .disabled(busy)
                                                        .label("Clear All")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.settings.excluded_audio_apps.clear();
                                                            this.emit_settings(cx);
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                                },
                            )
                            // Microphone device selector when enabled
                            .when(self.settings.include_microphone && !mics.is_empty(), |el| {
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
                                                .child("Mic Device:"),
                                        )
                                        .child({
                                            let active = self.settings.microphone_device_id.is_none();
                                            let btn = Button::new("cap-mic-default")
                                                .xsmall()
                                                .disabled(busy)
                                                .label("Default Input");
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.settings.microphone_device_id = None;
                                                this.emit_settings(cx);
                                                cx.notify();
                                            }))
                                        })
                                        .children(mics.into_iter().enumerate().map(|(i, m)| {
                                            let active = self.settings.microphone_device_id.as_deref()
                                                == Some(m.id.as_str());
                                            let dev_id = m.id.clone();
                                            let btn = Button::new(SharedString::from(format!(
                                                "cap-mic-{i}"
                                            )))
                                            .xsmall()
                                            .disabled(busy)
                                            .label(m.label);
                                            let btn =
                                                if active { btn.primary() } else { btn.ghost() };
                                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                                this.settings.microphone_device_id =
                                                    Some(dev_id.clone());
                                                this.emit_settings(cx);
                                                cx.notify();
                                            }))
                                        })),
                                )
                            })
                            // Auto-stop duration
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
                                            .child("Auto-Stop:"),
                                    )
                                    .when(!self.is_recording, |el| {
                                        el.children(AUTO_STOP_PRESETS.iter().copied().map(
                                            |(secs, label)| {
                                                let active = self.settings.auto_stop_seconds == secs;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "cap-stop-{label}"
                                                )))
                                                .xsmall()
                                                .disabled(busy)
                                                .label(label);
                                                let btn =
                                                    if active { btn.primary() } else { btn.ghost() };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.settings.auto_stop_seconds = secs;
                                                    this.emit_settings(cx);
                                                    cx.notify();
                                                }))
                                            },
                                        ))
                                    })
                                    // Dynamic in-recording auto-stop extension & cancel (Swift CaptureControlPanelView.autoStopMenu)
                                    .when(self.is_recording, |el| {
                                        let current_limit = self.active_auto_stop_secs;
                                        let status_lbl = match current_limit {
                                            Some(limit) => format!(
                                                "Stopping at {} ({} left)",
                                                format_duration(limit as f64),
                                                format_duration(
                                                    (limit as f64 - self.elapsed_secs).max(0.0)
                                                )
                                            ),
                                            None => "Manual stop".to_string(),
                                        };
                                        el.child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(0xfcd34d))
                                                .child(status_lbl),
                                        )
                                        .children(
                                            [(60u64, "+1m"), (300, "+5m"), (600, "+10m"), (1800, "+30m")]
                                                .into_iter()
                                                .map(|(add_s, lbl)| {
                                                    Button::new(SharedString::from(format!(
                                                        "cap-ext-{add_s}"
                                                    )))
                                                    .xsmall()
                                                    .outline()
                                                    .label(lbl)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.extend_auto_stop(add_s, cx);
                                                    }))
                                                }),
                                        )
                                        .when(current_limit.is_some(), |el| {
                                            el.child(
                                                Button::new("cap-ext-cancel")
                                                    .xsmall()
                                                    .danger()
                                                    .label("Cancel Auto-Stop")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.active_auto_stop_secs = None;
                                                        this.notice = Some(
                                                            "Auto-stop cancelled — recording will continue until stopped."
                                                                .into(),
                                                        );
                                                        cx.notify();
                                                    })),
                                            )
                                        })
                                    }),
                            )
                            // Output folder row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .pt_2()
                                    .border_t(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(105.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Output Folder:"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(0x93c5fd))
                                                    .truncate()
                                                    .child(output_dir_str),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                Button::new("cap-choose-dir")
                                                    .outline()
                                                    .xsmall()
                                                    .disabled(busy)
                                                    .label("Choose Folder…")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.pick_output_folder(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("cap-open-dir")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Open Folder")
                                                    .on_click(move |_, _, _| {
                                                        let _ = std::fs::create_dir_all(
                                                            &output_dir_for_open,
                                                        );
                                                        crate::reveal_path_on_disk(&output_dir_for_open);
                                                    }),
                                            ),
                                    ),
                            ),
                    )
                    // ── SCHEDULED CAPTURES PANEL ──────────────────────────────
                    .child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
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
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_muted)
                                            .child("SCHEDULED CAPTURES"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(format!(
                                                        "{} queued",
                                                        self.schedule_queue.entries().len()
                                                    )),
                                            )
                                            .when(self.schedule_queue.entries().len() >= 2, |el| {
                                                el.child(
                                                    Button::new("csched-cancel-all")
                                                        .danger()
                                                        .xsmall()
                                                        .label("Cancel All")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let ids: Vec<_> = this
                                                                .schedule_queue
                                                                .entries()
                                                                .iter()
                                                                .map(|e| e.id)
                                                                .collect();
                                                            for id in ids {
                                                                this.schedule_queue.remove(id);
                                                            }
                                                            this.schedule_queue.save_default();
                                                            this.reset_schedule_form();
                                                            this.notice = Some(
                                                                "Cancelled all scheduled recordings."
                                                                    .into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    ),
                            )
                            .child({
                                let preview_entry = self.schedule_form_times(now);
                                let preview_start = preview_entry.start_epoch_secs;
                                let has_conflict =
                                    self.schedule_queue.conflict(&preview_entry).is_some();
                                let is_editing = self.schedule_editing_id.is_some();
                                let offset = &local_utc_offset_at;
                                let form_times_text = match preview_entry.end_epoch_secs() {
                                    Some(end) => format!(
                                        "Starts {} · Stops at {}",
                                        format_wall_clock_with_day(preview_start, now, offset),
                                        format_wall_clock_hhmm(end, offset)
                                    ),
                                    None => format!(
                                        "Starts {} · No stop time",
                                        format_wall_clock_with_day(preview_start, now, offset)
                                    ),
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Start:"),
                                            )
                                            .children(SCHEDULE_DELAY_OPTIONS.iter().copied().map(
                                                |(secs, label)| {
                                                    let active = self.schedule_start_pinned.is_none()
                                                        && self.schedule_delay_secs == secs;
                                                    let btn = Button::new(SharedString::from(format!(
                                                        "csched-d-{secs}"
                                                    )))
                                                    .xsmall()
                                                    .label(label);
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                                        this.schedule_delay_secs = secs;
                                                        this.schedule_start_pinned = None;
                                                        cx.notify();
                                                    }))
                                                },
                                            ))
                                            .child(
                                                Button::new("csched-d-minus5")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("-5m")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(start) = this.schedule_start_pinned {
                                                            this.schedule_start_pinned =
                                                                Some(start.saturating_sub(300));
                                                        } else {
                                                            this.schedule_delay_secs = this
                                                                .schedule_delay_secs
                                                                .saturating_sub(300)
                                                                .max(60);
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("csched-d-plus15")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+15m")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(start) = this.schedule_start_pinned {
                                                            this.schedule_start_pinned =
                                                                Some(start.saturating_add(900));
                                                        } else {
                                                            this.schedule_delay_secs =
                                                                this.schedule_delay_secs.saturating_add(900);
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("csched-d-plus1h")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+1h")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        if let Some(start) = this.schedule_start_pinned {
                                                            this.schedule_start_pinned =
                                                                Some(start.saturating_add(3600));
                                                        } else {
                                                            this.schedule_delay_secs =
                                                                this.schedule_delay_secs.saturating_add(3600);
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(0x93c5fd))
                                                    .child(format!(
                                                        "(in {})",
                                                        format_duration(
                                                            preview_start.saturating_sub(now) as f64
                                                        )
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .ml_2()
                                                    .w(px(95.0))
                                                    .child(Input::new(&self.schedule_time_input).xsmall()),
                                            )
                                            .child(
                                                Button::new("csched-apply-clock")
                                                    .outline()
                                                    .xsmall()
                                                    .label("Set HH:MM")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.apply_wall_clock_schedule(cx);
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Duration:"),
                                            )
                                            .children(SCHEDULE_DURATION_OPTIONS.iter().copied().map(
                                                |(dur, label)| {
                                                    let active = self.schedule_duration_secs == dur;
                                                    let btn = Button::new(SharedString::from(format!(
                                                        "csched-l-{label}"
                                                    )))
                                                    .xsmall()
                                                    .label(label);
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                                        this.schedule_duration_secs = dur;
                                                        cx.notify();
                                                    }))
                                                },
                                            ))
                                            .child(
                                                Button::new("csched-l-plus15")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+15m")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let cur = this
                                                            .schedule_duration_secs
                                                            .unwrap_or(0);
                                                        this.schedule_duration_secs =
                                                            Some(cur.saturating_add(900));
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("csched-l-plus1h")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("+1h")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let cur = this
                                                            .schedule_duration_secs
                                                            .unwrap_or(0);
                                                        this.schedule_duration_secs =
                                                            Some(cur.saturating_add(3600));
                                                        cx.notify();
                                                    })),
                                            )
                                            .when_some(self.schedule_duration_secs, |el, d| {
                                                el.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x93c5fd))
                                                        .child(format!(
                                                            "({})",
                                                            format_duration(d as f64)
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("csched-add")
                                                    .outline()
                                                    .xsmall()
                                                    .disabled(
                                                        self.selected_backend.is_none()
                                                            || has_conflict
                                                            || self.schedule_duration_secs == Some(0),
                                                    )
                                                    .label(if is_editing { "Save" } else { "+ Schedule" })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.schedule_capture(cx);
                                                    })),
                                            )
                                            .when(is_editing, |el| {
                                                el.child(
                                                    Button::new("csched-edit-cancel")
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Cancel Edit")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.reset_schedule_form();
                                                            this.notice = None;
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child(if is_editing {
                                                format!("Editing scheduled recording · {form_times_text}")
                                            } else {
                                                form_times_text
                                            }),
                                    )
                                    .when(has_conflict, |el| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0xfcd34d))
                                                .child("⚠ Overlaps an already scheduled recording. Adjust Start or Duration."),
                                        )
                                    })
                            })
                            .children(self.schedule_queue.entries().iter().map(|entry| {
                                let id = entry.id;
                                let remaining = entry.start_epoch_secs.saturating_sub(now);
                                let offset = &local_utc_offset_at;
                                let starts = format_wall_clock_with_day(entry.start_epoch_secs, now, offset);
                                let stop_label = entry
                                    .end_epoch_secs()
                                    .map(|end| format!("Stops at {}", format_wall_clock_hhmm(end, offset)))
                                    .unwrap_or_else(|| "No stop time".to_string());
                                let is_edited = self.schedule_editing_id == Some(id);
                                div()
                                    .w_full()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(7.0))
                                    .bg(design::surface::SUBSURFACE)
                                    .border(design::HAIRLINE)
                                    .border_color(if is_edited {
                                        rgb(0x60a5fa)
                                    } else {
                                        design::ring::SUBTLE
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .child(format!(
                                                "⏱ {}  ·  Starts {} (in {})  ·  {}",
                                                entry.label,
                                                starts,
                                                format_duration(remaining as f64),
                                                stop_label
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new(SharedString::from(format!("csched-edit-{id}")))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Edit")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.edit_scheduled_capture(id, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new(SharedString::from(format!("csched-rm-{id}")))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Cancel")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.schedule_queue.remove(id);
                                                        this.schedule_queue.save_default();
                                                        if this.schedule_editing_id == Some(id) {
                                                            this.reset_schedule_form();
                                                        }
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                            })),
                    )
                    // ── RECENT CAPTURES LIST ──────────────────────────────────
                    .when(!self.recent_captures.is_empty(), |el| {
                        let session_recordings: Vec<PathBuf> = self
                            .recent_captures
                            .iter()
                            .filter(|c| !c.is_screenshot)
                            .map(|c| c.path.clone())
                            .collect();
                        let reveal_target = session_reveal_target(
                            &self
                                .recent_captures
                                .iter()
                                .map(|c| c.path.clone())
                                .collect::<Vec<_>>(),
                        );
                        el.child(
                            div()
                                .w_full()
                                .p_4()
                                .rounded(design::radius::XL)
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
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme_muted)
                                                .child(format!(
                                                    "SAVED THIS SESSION ({})",
                                                    self.recent_captures.len()
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .when(!session_recordings.is_empty(), |el| {
                                                    let count = session_recordings.len();
                                                    el.child(
                                                        Button::new("cap-session-enqueue-all")
                                                            .outline()
                                                            .xsmall()
                                                            .label(if count == 1 {
                                                                "Add to Encoding Queue"
                                                            } else {
                                                                "Add All to Encoding Queue"
                                                            })
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    for path in &session_recordings {
                                                                        cx.emit(
                                                                            CaptureEvent::EnqueueRecording(
                                                                                path.clone(),
                                                                            ),
                                                                        );
                                                                    }
                                                                },
                                                            )),
                                                    )
                                                })
                                                .when_some(reveal_target, |el, target| {
                                                    el.child(
                                                        Button::new("cap-session-reveal")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("Show in Folder")
                                                            .on_click(move |_, _, _| {
                                                                crate::reveal_path_on_disk(&target);
                                                            }),
                                                    )
                                                })
                                                .child(
                                                    Button::new("cap-session-clear")
                                                        .ghost()
                                                        .xsmall()
                                                        .tooltip("Clear this list (files stay on disk)")
                                                        .label("Clear")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.recent_captures.clear();
                                                            cx.notify();
                                                        })),
                                                ),
                                        ),
                                )
                                .children(self.recent_captures.iter().map(|item| {
                                    let id = item.id;
                                    let name = item
                                        .path
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("capture")
                                        .to_string();
                                    let path_drag = item.path.clone();
                                    let path_copy = item.path.clone();
                                    let path_reveal = item.path.clone();
                                    let path_queue = item.path.clone();
                                    let path_tl = item.path.clone();
                                    let detail = match item.duration_secs {
                                        Some(d) => format!(
                                            "{}  ·  {}",
                                            format_duration(d),
                                            format_bytes(item.size_bytes)
                                        ),
                                        None => format!(
                                            "Screenshot  ·  {}",
                                            format_bytes(item.size_bytes)
                                        ),
                                    };
                                    div()
                                        .w_full()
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
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .truncate()
                                                        .child(name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme_muted)
                                                        .child(detail),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(render_draggable_file_chip(
                                                    SharedString::from(format!("cap-drag-{id}")),
                                                    path_drag,
                                                    name,
                                                    item.preview_thumb.clone(),
                                                ))
                                                .when(!item.is_screenshot, |el| {
                                                    el.child(
                                                        Button::new(SharedString::from(format!(
                                                            "cap-q-{id}"
                                                        )))
                                                        .outline()
                                                        .xsmall()
                                                        .label("Add to Queue")
                                                        .on_click(cx.listener(
                                                            move |_, _, _, cx| {
                                                                cx.emit(
                                                                    CaptureEvent::EnqueueRecording(
                                                                        path_queue.clone(),
                                                                    ),
                                                                );
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        Button::new(SharedString::from(format!(
                                                            "cap-tl-{id}"
                                                        )))
                                                        .ghost()
                                                        .xsmall()
                                                        .label("Timeline")
                                                        .on_click(cx.listener(
                                                            move |_, _, _, cx| {
                                                                cx.emit(
                                                                    CaptureEvent::OpenInTimeline(
                                                                        path_tl.clone(),
                                                                    ),
                                                                );
                                                            },
                                                        )),
                                                    )
                                                })
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "cap-cp-{id}"
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Copy Path")
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let s =
                                                                path_copy.display().to_string();
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    s.clone(),
                                                                ),
                                                            );
                                                            this.notice =
                                                                Some(format!("Copied path: {s}"));
                                                            cx.notify();
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "cap-rev-{id}"
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Open Folder")
                                                    .on_click(move |_, _, _| {
                                                        crate::reveal_path_on_disk(&path_reveal);
                                                    }),
                                                ),
                                        )
                                })),
                        )
                    }),
            )
    }
}

/// Lowest level Swift's `AudioMeterView` shows.
const CAPTURE_METER_DISPLAY_FLOOR_DB: f32 = -50.0;
const CAPTURE_METER_BAR_W: f32 = 120.0;

/// Fraction of a meter bar for a peak level (Swift `AudioMeterView`, -50…0 dBFS).
fn capture_meter_fraction(db: f32) -> f32 {
    ((db.max(CAPTURE_METER_FLOOR_DB) - CAPTURE_METER_DISPLAY_FLOOR_DB)
        / -CAPTURE_METER_DISPLAY_FLOOR_DB)
        .clamp(0.0, 1.0)
}

/// One labelled stereo meter: L and R bars revealing Swift's stationary green → yellow → red
/// gradient (red from -10 dB, yellow at -20, green below -30).
fn capture_level_meter(
    label: &'static str,
    levels: CaptureAudioLevels,
    active: bool,
    muted: Hsla,
) -> Div {
    let bar = |channel: &'static str, db: f32| {
        let (green, yellow, red) = (rgb(0x22c55e), rgb(0xeab308), rgb(0xef4444));
        let gradient = div()
            .flex()
            .w(px(CAPTURE_METER_BAR_W))
            .h_full()
            .child(div().h_full().w(relative(0.4)).bg(green))
            .child(
                div()
                    .h_full()
                    .w(relative(0.2))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(green, 0.0),
                        linear_color_stop(yellow, 1.0),
                    )),
            )
            .child(
                div()
                    .h_full()
                    .w(relative(0.2))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(yellow, 0.0),
                        linear_color_stop(red, 1.0),
                    )),
            )
            .child(div().h_full().w(relative(0.2)).bg(red));
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w(px(8.0))
                    .text_size(px(9.0))
                    .text_color(muted)
                    .child(channel),
            )
            .child(
                div()
                    .relative()
                    .w(px(CAPTURE_METER_BAR_W))
                    .h(px(5.0))
                    .rounded(px(2.0))
                    .bg(rgba(0xffffff1a))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(px(CAPTURE_METER_BAR_W * capture_meter_fraction(db)))
                            .overflow_hidden()
                            .child(gradient),
                    ),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .opacity(if active { 1.0 } else { 0.45 })
        .child(div().text_xs().text_color(muted).child(label))
        .child(bar("L", levels.left_db))
        .child(bar("R", levels.right_db))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn capture_meters_span_swifts_minus_50_db_range() {
        assert_eq!(capture_meter_fraction(0.0), 1.0);
        assert_eq!(capture_meter_fraction(-25.0), 0.5);
        assert_eq!(capture_meter_fraction(-50.0), 0.0);
        assert_eq!(capture_meter_fraction(CAPTURE_METER_FLOOR_DB), 0.0);
        assert_eq!(capture_meter_fraction(3.0), 1.0);
    }

    #[::core::prelude::v1::test]
    fn recording_clock_switches_to_hours() {
        assert_eq!(format_recording_clock(0.0), "0:00");
        assert_eq!(format_recording_clock(245.7), "4:05");
        assert_eq!(format_recording_clock(3723.0), "1:02:03");
        assert_eq!(format_recording_clock(-3.0), "0:00");
    }

    #[::core::prelude::v1::test]
    fn session_reveal_target_picks_file_or_shared_folder() {
        assert_eq!(session_reveal_target(&[]), None);
        let one = PathBuf::from("/caps/a.mov");
        assert_eq!(session_reveal_target(std::slice::from_ref(&one)), Some(one.clone()));
        let same_dir = [one.clone(), PathBuf::from("/caps/b.mov")];
        assert_eq!(session_reveal_target(&same_dir), Some(PathBuf::from("/caps")));
        // Output folder changed mid-session: reveal the newest file's folder instead.
        let mixed = [one.clone(), PathBuf::from("/other/b.mov")];
        assert_eq!(session_reveal_target(&mixed), Some(one));
    }
}
