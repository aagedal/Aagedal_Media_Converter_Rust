use crate::mpv_preview::{mpv_frame_to_render_image, png_bytes_to_render_image};
use amc_core::{QueueItemId, TrimPlan, format_duration, format_timecode};
use amc_media::{MpvPlayer, MpvState, extract_filmstrip_png, extract_waveform_png};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type TrimSyncCallback = Arc<dyn Fn(QueueItemId, TrimPlan) + Send + Sync>;

pub struct FullscreenPlayerView {
    focus_handle: FocusHandle,
    item_id: QueueItemId,
    title: String,
    source_fps: f64,
    player: Option<Arc<Mutex<MpvPlayer>>>,
    init_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    filmstrip: Option<Arc<RenderImage>>,
    waveform: Option<Arc<RenderImage>>,
    state: MpvState,
    trim: TrimPlan,
    show_hud: bool,
    on_trim_changed: Option<TrimSyncCallback>,
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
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
        let source_fps = fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(25.0);

        let (player, init_error) = match MpvPlayer::new() {
            Ok(mut p) => {
                if let Err(err) = p.load_file_at(&path, trim.start) {
                    (Some(Arc::new(Mutex::new(p))), Some(err.to_string()))
                } else {
                    let _ = p.set_ab_loop(trim.start, trim.end);
                    (Some(Arc::new(Mutex::new(p))), None)
                }
            }
            Err(e) => (None, Some(e.to_string())),
        };

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let initial_state = MpvState {
            position: trim.start.unwrap_or(0.0),
            duration: duration.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0),
            paused: false,
            ..Default::default()
        };

        let mut view = Self {
            focus_handle,
            item_id,
            title,
            source_fps,
            player,
            init_error,
            current_frame: None,
            filmstrip: None,
            waveform: None,
            state: initial_state,
            trim,
            show_hud: true,
            on_trim_changed,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            _poll_task: None,
        };

        if view.player.is_some() {
            view.start_render_loop(cx);
        }

        if let Some(ffmpeg) = ffmpeg_path {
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
                        view.filmstrip = Some(img);
                        cx.notify();
                    });
                }
            })
            .detach();

            cx.spawn(async move |this, cx| {
                let wave = cx
                    .background_executor()
                    .spawn(async move {
                        extract_waveform_png(&ffmpeg, &path, 1280, 64)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;
                if let Some(img) = wave {
                    let _ = this.update(cx, |view, cx| {
                        view.waveform = Some(img);
                        cx.notify();
                    });
                }
            })
            .detach();
        }

        view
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

                let p = player.clone();
                let tick = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(guard) = p.lock() else {
                            return None;
                        };
                        let state = guard.state();
                        let frame = if guard.has_frame_update() {
                            guard
                                .render_rgba(1280, 720)
                                .ok()
                                .and_then(mpv_frame_to_render_image)
                        } else {
                            None
                        };
                        Some((state, frame))
                    })
                    .await;

                let Some((state, frame)) = tick else {
                    break;
                };

                let ok = this.update(cx, |view, cx| {
                    let state_changed = (view.state.position - state.position).abs() > 0.015
                        || view.state.paused != state.paused
                        || (view.state.speed - state.speed).abs() > 0.01
                        || view.state.reverse != state.reverse
                        || (view.state.duration - state.duration).abs() > 0.05;
                    view.state = state;
                    if let Some(img) = frame {
                        view.current_frame = Some(img);
                        cx.notify();
                    } else if state_changed {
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

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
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

    fn seek_absolute(&mut self, secs: f64, cx: &mut Context<Self>) {
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.seek_absolute(secs);
            self.state = guard.state();
        }
        cx.notify();
    }

    fn apply_trim(&mut self, next: TrimPlan, cx: &mut Context<Self>) {
        self.trim = next.clone();
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_ab_loop(next.start, next.end);
        }
        if let Some(cb) = &self.on_trim_changed {
            cb(self.item_id, next);
        }
        cx.notify();
    }

    fn set_trim_in(&mut self, cx: &mut Context<Self>) {
        let pos = self.state.position.max(0.0);
        let mut next = self.trim.clone();
        next.start = if pos <= 0.02 { None } else { Some(pos) };
        if let (Some(s), Some(e)) = (next.start, next.end)
            && e <= s + 0.05
        {
            next.end = None;
        }
        self.apply_trim(next, cx);
    }

    fn set_trim_out(&mut self, cx: &mut Context<Self>) {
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
        self.apply_trim(next, cx);
    }

    fn clear_trim(&mut self, cx: &mut Context<Self>) {
        self.apply_trim(TrimPlan::default(), cx);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.control
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.alt
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" | "f" => {
                window.remove_window();
            }
            "space" => self.toggle_pause(cx),
            "j" => self.shuttle_jkl(-1, cx),
            "k" => self.shuttle_jkl(0, cx),
            "l" => self.shuttle_jkl(1, cx),
            "left" => self.step_frame(false, cx),
            "right" => self.step_frame(true, cx),
            "home" => self.seek_absolute(self.trim.start.unwrap_or(0.0), cx),
            "end" => {
                let target = self
                    .trim
                    .end
                    .unwrap_or_else(|| (self.state.duration - 0.1).max(0.0));
                self.seek_absolute(target, cx);
            }
            "i" => self.set_trim_in(cx),
            "o" => self.set_trim_out(cx),
            "h" => {
                self.show_hud = !self.show_hud;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for FullscreenPlayerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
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
        let tc = format_timecode(self.state.position, self.source_fps);
        let dur_tc = format_timecode(dur, self.source_fps);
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

        div()
            .size_full()
            .bg(rgb(0x090a0d))
            .text_color(theme.foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .flex()
            .flex_col()
            // Top Studio Title Bar
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_2()
                    .bg(rgb(0x13151a))
                    .border_b_1()
                    .border_color(rgba(0xffffff14))
                    .flex()
                    .items_center()
                    .justify_between()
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
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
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
            )
            // Full Video Canvas
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0x050608))
                    .when_some(self.current_frame.clone(), |el, frame| {
                        el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    })
                    .when(self.current_frame.is_none(), |el| {
                        let msg = self
                            .init_error
                            .clone()
                            .unwrap_or_else(|| "Decoding video…".to_string());
                        el.child(div().text_sm().text_color(theme.muted_foreground).child(msg))
                    })
                    // Large SMPTE Timecode HUD overlay
                    .when(self.show_hud, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top_4()
                                .right_4()
                                .px_4()
                                .py_2()
                                .rounded(px(8.0))
                                .bg(rgba(0x000000bb))
                                .border_1()
                                .border_color(rgba(0xffffff22))
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .text_2xl()
                                        .font_weight(FontWeight::BOLD)
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(rgb(0xf8fafc))
                                        .child(tc.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{} / {}  (TC Dur {dur_tc})",
                                            format_duration(self.state.position),
                                            format_duration(dur)
                                        )),
                                ),
                        )
                        .when_some(speed_badge, |el, badge| {
                            el.child(
                                div()
                                    .absolute()
                                    .top_4()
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
                    }),
            )
            // Bottom Transport + Waveform/Filmstrip Timeline Deck
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(rgb(0x13151a))
                    .border_t_1()
                    .border_color(rgba(0xffffff14))
                    .flex()
                    .flex_col()
                    .gap_2()
                    // Scrubbing timeline
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(56.0))
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(rgb(0x0d0e11))
                            .border_1()
                            .border_color(rgba(0xffffff18))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.focus_handle.focus(window, cx);
                                    let bounds = bounds_click.get();
                                    let w = f32::from(bounds.size.width).max(1.0);
                                    let rel_x = (f32::from(ev.position.x)
                                        - f32::from(bounds.origin.x))
                                    .clamp(0.0, w);
                                    let frac = (rel_x / w) as f64;
                                    this.seek_absolute(frac * this.state.duration.max(0.0), cx);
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
                            // In/Out markers
                            .when(has_trim, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(in_frac))
                                        .w(px(3.0))
                                        .bg(rgb(0xf59e0b)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(out_frac.min(0.995)))
                                        .w(px(3.0))
                                        .bg(rgb(0xf59e0b)),
                                )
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
                                    ),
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
            )
    }
}
