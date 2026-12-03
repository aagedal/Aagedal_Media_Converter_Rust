use amc_core::{format_duration, format_timecode};
use amc_media::{MpvFrame, MpvPlayer, MpvState};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Converts an RGBA8 `MpvFrame` into a GPUI `RenderImage` ready to paint via `img(...)`.
/// Note: GPUI expects BGRA pixel order inside `image::RgbaImage` frames on both Linux/Vulkan and macOS/Metal.
pub fn mpv_frame_to_render_image(mut frame: MpvFrame) -> Option<Arc<RenderImage>> {
    for px in frame.rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // RGBA -> BGRA for GPUI RenderImage
    }
    let buf = RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(buf)])))
}

/// Converts PNG bytes (e.g. from `extract_thumbnail_png`) into a GPUI `RenderImage`.
pub fn png_bytes_to_render_image(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut rgba = image::load_from_memory(png).ok()?.into_rgba8();
    for px in rgba.as_flat_samples_mut().samples.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // RGBA -> BGRA for GPUI RenderImage
    }
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(rgba)])))
}

pub struct MpvPreviewView {
    player: Option<Arc<Mutex<MpvPlayer>>>,
    init_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    state: MpvState,
    loaded_file: Option<PathBuf>,
    source_fps: f64,
    _poll_task: Option<Task<()>>,
}

impl MpvPreviewView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (player, init_error) = match MpvPlayer::new() {
            Ok(p) => (Some(Arc::new(Mutex::new(p))), None),
            Err(e) => (None, Some(e.to_string())),
        };

        let mut view = Self {
            player,
            init_error,
            current_frame: None,
            state: MpvState::default(),
            loaded_file: None,
            source_fps: 25.0,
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

    pub fn load_file(&mut self, path: &Path, fps: Option<f64>, cx: &mut Context<Self>) {
        self.loaded_file = Some(path.to_path_buf());
        self.source_fps = fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(25.0);
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock() {
                if let Err(err) = guard.load_file(path) {
                    tracing::warn!("libmpv load_file failed: {err}");
                    self.init_error = Some(err.to_string());
                } else {
                    self.init_error = None;
                }
            }
        cx.notify();
    }

    pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock() {
                let _ = guard.toggle_pause();
                self.state = guard.state();
            }
        cx.notify();
    }

    pub fn seek_relative(&mut self, delta: f64, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock() {
                let _ = guard.seek_relative(delta);
                self.state = guard.state();
            }
        cx.notify();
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
                        || (view.state.duration - state.duration).abs() > 0.05;
                    view.state = state;
                    if let Some(img) = maybe_frame {
                        view.current_frame = Some(img);
                    }
                    if changed {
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
}

impl Render for MpvPreviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pct = if self.state.duration > 0.0 {
            ((self.state.position / self.state.duration) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };

        let tc = format_timecode(self.state.position, self.source_fps);
        let dur_str = format_duration(self.state.duration);
        let pos_str = format_duration(self.state.position);
        let play_label = if self.state.paused { "Play" } else { "Pause" };
        let frame_step = 1.0 / self.source_fps.max(1.0);

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                // Video viewport container with overlaid timecode HUD
                div()
                    .relative()
                    .w_full()
                    .h(px(230.0))
                    .rounded(px(8.0))
                    .overflow_hidden()
                    .bg(rgb(0x0d0e11))
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(self.current_frame.clone(), |el, frame| {
                        el.child(
                            img(frame)
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .when(self.current_frame.is_none(), |el| {
                        let msg = if let Some(err) = &self.init_error {
                            format!("libmpv unavailable: {err}")
                        } else if self.loaded_file.is_some() {
                            "Decoding preview frame...".to_string()
                        } else {
                            "Select a clip and click Preview to test embedded libmpv".to_string()
                        };
                        el.child(
                            div()
                                .px_4()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(msg),
                        )
                    })
                    .child(
                        // Native GPUI timecode overlay proving GPUI renders cleanly over libmpv frames
                        div()
                            .absolute()
                            .bottom_2()
                            .right_2()
                            .px_2()
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba(0x000000aa))
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(rgb(0xf5f5f5))
                            .child(tc),
                    ),
            )
            .child(Progress::new("mpv-timeline").value(pct))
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
                                Button::new("mpv-back-5")
                                    .ghost()
                                    .xsmall()
                                    .label("-5s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.seek_relative(-5.0, cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-back-1f")
                                    .ghost()
                                    .xsmall()
                                    .label("-1f")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_relative(-frame_step, cx);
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
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_relative(frame_step, cx);
                                    })),
                            )
                            .child(
                                Button::new("mpv-fwd-5")
                                    .ghost()
                                    .xsmall()
                                    .label("+5s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.seek_relative(5.0, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(format!("{pos_str} / {dur_str}")),
                    ),
            )
    }
}
