use crate::design;
use crate::icons::{AmcIcon, icon};
#[cfg(target_os = "macos")]
use crate::macos_metal::{LayerPlacement, MacMetalVideoHost};
use crate::queue_card::render_draggable_file_chip;
use amc_core::{
    AudioMeterSample, AudioMeterTrack, AudioSpectrumTrack, Chapter, CropAspectPreset, CropRect,
    KeyframeIndex, MAX_METER_CHANNELS, METER_FLOOR_DB, MediaAdjustments, PlaybackLoudnessSnapshot,
    QueueItemId, SPECTRUM_BANDS, ShortcutCommand, ShortcutMap, ShortcutScope, TrimPlan,
    db_to_meter_fraction, format_duration, format_timecode, meter_channel_labels,
    offset_timecode_by_seconds, parse_timecode_jump,
};
use amc_media::{
    MpvFrame, MpvPlayer, MpvState, extract_audio_meter_track_for_stream,
    extract_audio_spectrum_track_for_stream, extract_filmstrip_png,
    extract_playback_lufs_timeline_for_stream, extract_waveform_png_for_stream_channels,
    probe_keyframes,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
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
enum PreviewTrackMenu {
    Audio,
    Subtitle,
}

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TimelineDragMode {
    None,
    Scrub,
    TrimIn,
    TrimOut,
    /// Cmd/Ctrl+drag anywhere on the timeline paints a new In/Out range from `anchor_secs`.
    PaintRange { anchor_secs: f64 },
    /// Shift+drag inside the active trim region slides the entire window preserving duration.
    SlideWindow {
        anchor_secs: f64,
        orig_start: f64,
        orig_end: f64,
    },
    /// Alt/Option+drag on either trim handle symmetrically scales In & Out around `center_secs`.
    SymmetricTrim { center_secs: f64 },
}

/// Generates a cached subtle studio checkerboard `RenderImage` for alpha-channel video backdrops.
pub(crate) fn alpha_checkerboard_image() -> Arc<RenderImage> {
    static CACHE: std::sync::OnceLock<Arc<RenderImage>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let w = 256u32;
            let h = 144u32;
            let tile = 8u32;
            let mut img = RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let light = ((x / tile) + (y / tile)).is_multiple_of(2);
                    // BGRA byte order expected by GPUI RenderImage
                    let c = if light { 0x30 } else { 0x20 };
                    img.put_pixel(x, y, image::Rgba([c, c, c, 0xff]));
                }
            }
            Arc::new(RenderImage::new(smallvec![Frame::new(img)]))
        })
        .clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CropDragMode {
    Move,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
    ResizeN,
    ResizeS,
    ResizeW,
    ResizeE,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimecodeDisplayMode {
    Smpte,
    SourceTimecode,
    Frames,
}

impl TimecodeDisplayMode {
    pub(crate) fn from_setting(mode: amc_core::PlayerTimecodeDisplayMode) -> Self {
        match mode {
            amc_core::PlayerTimecodeDisplayMode::RelativeSmpte => Self::Smpte,
            amc_core::PlayerTimecodeDisplayMode::SourceTimecode => Self::SourceTimecode,
            amc_core::PlayerTimecodeDisplayMode::Frames => Self::Frames,
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Smpte => Self::SourceTimecode,
            Self::SourceTimecode => Self::Frames,
            Self::Frames => Self::Smpte,
        }
    }

    pub(crate) fn format_position(self, position_secs: f64, fps: f64) -> String {
        self.format_position_with_source(position_secs, fps, None)
    }

    pub(crate) fn format_position_with_source(
        self,
        position_secs: f64,
        fps: f64,
        source_tc: Option<&str>,
    ) -> String {
        let pos = position_secs.max(0.0);
        match self {
            Self::Smpte => format_timecode(pos, fps),
            Self::SourceTimecode => {
                if let Some(src) = source_tc
                    && let Some(shifted) = offset_timecode_by_seconds(src, pos, fps)
                {
                    format!("SRC {shifted}")
                } else {
                    format!("SRC {}", format_timecode(pos, fps))
                }
            }
            Self::Frames => {
                let frame = (pos * fps.max(1.0)).round() as u64;
                format!("F {frame}")
            }
        }
    }
}

/// Computes an updated `CropRect` given a drag mode, starting rect, and normalized picture delta `(dx, dy)`.
#[cfg(test)]
fn apply_crop_drag(
    mode: CropDragMode,
    start: &CropRect,
    dx: f64,
    dy: f64,
    src_aspect: f64,
) -> CropRect {
    apply_crop_drag_with_options(mode, start, dx, dy, src_aspect, false, false)
}

fn apply_crop_drag_with_options(
    mode: CropDragMode,
    start: &CropRect,
    dx: f64,
    dy: f64,
    src_aspect: f64,
    force_lock_aspect: bool,
    center_scale: bool,
) -> CropRect {
    const MIN_DIM: f64 = 0.08;
    // Alt/Option+drag symmetrically scales around the starting crop rect center.
    if center_scale && mode != CropDragMode::Move {
        let cx = start.x + start.width * 0.5;
        let cy = start.y + start.height * 0.5;
        let max_half_w = cx.min(1.0 - cx).max(MIN_DIM * 0.5);
        let max_half_h = cy.min(1.0 - cy).max(MIN_DIM * 0.5);
        let sign_x = match mode {
            CropDragMode::ResizeNW | CropDragMode::ResizeSW | CropDragMode::ResizeW => -1.0,
            CropDragMode::ResizeNE | CropDragMode::ResizeSE | CropDragMode::ResizeE => 1.0,
            _ => 0.0,
        };
        let sign_y = match mode {
            CropDragMode::ResizeNW | CropDragMode::ResizeNE | CropDragMode::ResizeN => -1.0,
            CropDragMode::ResizeSW | CropDragMode::ResizeSE | CropDragMode::ResizeS => 1.0,
            _ => 0.0,
        };
        let mut half_w = (start.width * 0.5 + sign_x * dx).clamp(MIN_DIM * 0.5, max_half_w);
        let mut half_h = (start.height * 0.5 + sign_y * dy).clamp(MIN_DIM * 0.5, max_half_h);
        let locked_ratio = start.preset.and_then(|p| p.ratio()).or_else(|| {
            force_lock_aspect.then(|| (start.width / start.height.max(0.001)) * src_aspect)
        });
        let mut next = start.clone();
        if let Some(target_ratio) = locked_ratio {
            let norm_ratio = target_ratio / src_aspect.max(0.01);
            if sign_x != 0.0 {
                half_h = (half_w / norm_ratio).clamp(MIN_DIM * 0.5, max_half_h);
                half_w = (half_h * norm_ratio).clamp(MIN_DIM * 0.5, max_half_w);
            } else {
                half_w = (half_h * norm_ratio).clamp(MIN_DIM * 0.5, max_half_w);
                half_h = (half_w / norm_ratio).clamp(MIN_DIM * 0.5, max_half_h);
            }
        } else {
            next.preset = None;
        }
        next.x = (cx - half_w).clamp(0.0, 1.0 - MIN_DIM);
        next.y = (cy - half_h).clamp(0.0, 1.0 - MIN_DIM);
        let max_w = (1.0 - next.x).max(0.0);
        let max_h = (1.0 - next.y).max(0.0);
        next.width = (half_w * 2.0).clamp(MIN_DIM.min(max_w), max_w);
        next.height = (half_h * 2.0).clamp(MIN_DIM.min(max_h), max_h);
        return next;
    }
    let mut next = start.clone();
    match mode {
        CropDragMode::Move => {
            next.x = (start.x + dx).clamp(0.0, (1.0 - start.width).max(0.0));
            next.y = (start.y + dy).clamp(0.0, (1.0 - start.height).max(0.0));
        }
        CropDragMode::ResizeN | CropDragMode::ResizeS | CropDragMode::ResizeW | CropDragMode::ResizeE => {
            let right0 = start.x + start.width;
            let bottom0 = start.y + start.height;
            let (mut x0, mut y0, mut x1, mut y1) = match mode {
                CropDragMode::ResizeN => (
                    start.x,
                    (start.y + dy).clamp(0.0, (bottom0 - MIN_DIM).max(0.0)),
                    right0,
                    bottom0,
                ),
                CropDragMode::ResizeS => (
                    start.x,
                    start.y,
                    right0,
                    (bottom0 + dy).clamp((start.y + MIN_DIM).min(1.0), 1.0),
                ),
                CropDragMode::ResizeW => (
                    (start.x + dx).clamp(0.0, (right0 - MIN_DIM).max(0.0)),
                    start.y,
                    right0,
                    bottom0,
                ),
                CropDragMode::ResizeE => (
                    start.x,
                    start.y,
                    (right0 + dx).clamp((start.x + MIN_DIM).min(1.0), 1.0),
                    bottom0,
                ),
                _ => unreachable!(),
            };
            // Edge resize switches aspect to freeform unless Shift/preset locks it
            let locked_ratio = start.preset.and_then(|p| p.ratio()).or_else(|| {
                force_lock_aspect.then(|| (start.width / start.height.max(0.001)) * src_aspect)
            });
            if let Some(target_ratio) = locked_ratio {
                let norm_ratio = target_ratio / src_aspect.max(0.01);
                match mode {
                    CropDragMode::ResizeN | CropDragMode::ResizeS => {
                        let h = (y1 - y0).clamp(MIN_DIM, 1.0);
                        let w = (h * norm_ratio).clamp(MIN_DIM, 1.0);
                        let cx = (start.x + right0) * 0.5;
                        x0 = (cx - w * 0.5).clamp(0.0, (1.0 - w).max(0.0));
                        x1 = (x0 + w).min(1.0);
                    }
                    CropDragMode::ResizeW | CropDragMode::ResizeE => {
                        let w = (x1 - x0).clamp(MIN_DIM, 1.0);
                        let h = (w / norm_ratio).clamp(MIN_DIM, 1.0);
                        let cy = (start.y + bottom0) * 0.5;
                        y0 = (cy - h * 0.5).clamp(0.0, (1.0 - h).max(0.0));
                        y1 = (y0 + h).min(1.0);
                    }
                    _ => {}
                }
            } else {
                next.preset = None;
            }
            next.x = x0.clamp(0.0, 1.0 - MIN_DIM);
            next.y = y0.clamp(0.0, 1.0 - MIN_DIM);
            let max_w = (1.0 - next.x).max(0.0);
            let max_h = (1.0 - next.y).max(0.0);
            next.width = (x1 - x0).clamp(MIN_DIM.min(max_w), max_w);
            next.height = (y1 - y0).clamp(MIN_DIM.min(max_h), max_h);
        }
        CropDragMode::ResizeNW | CropDragMode::ResizeNE | CropDragMode::ResizeSW | CropDragMode::ResizeSE => {
            let right0 = start.x + start.width;
            let bottom0 = start.y + start.height;

            let (mut x0, mut y0, mut x1, mut y1) = match mode {
                CropDragMode::ResizeNW => (
                    (start.x + dx).clamp(0.0, (right0 - MIN_DIM).max(0.0)),
                    (start.y + dy).clamp(0.0, (bottom0 - MIN_DIM).max(0.0)),
                    right0,
                    bottom0,
                ),
                CropDragMode::ResizeNE => (
                    start.x,
                    (start.y + dy).clamp(0.0, (bottom0 - MIN_DIM).max(0.0)),
                    (right0 + dx).clamp((start.x + MIN_DIM).min(1.0), 1.0),
                    bottom0,
                ),
                CropDragMode::ResizeSW => (
                    (start.x + dx).clamp(0.0, (right0 - MIN_DIM).max(0.0)),
                    start.y,
                    right0,
                    (bottom0 + dy).clamp((start.y + MIN_DIM).min(1.0), 1.0),
                ),
                CropDragMode::ResizeSE => (
                    start.x,
                    start.y,
                    (right0 + dx).clamp((start.x + MIN_DIM).min(1.0), 1.0),
                    (bottom0 + dy).clamp((start.y + MIN_DIM).min(1.0), 1.0),
                ),
                _ => unreachable!(),
            };

            let mut w = (x1 - x0).clamp(MIN_DIM, 1.0);

            // Preserve locked aspect ratio when a preset ratio is active or Shift is held
            let locked_ratio = start.preset.and_then(|p| p.ratio()).or_else(|| {
                force_lock_aspect.then(|| (start.width / start.height.max(0.001)) * src_aspect)
            });
            if let Some(target_ratio) = locked_ratio {
                let norm_ratio = target_ratio / src_aspect.max(0.01);
                // Derive height from width, then clamp to available anchor room
                let mut adj_h = w / norm_ratio;
                let max_h = match mode {
                    CropDragMode::ResizeNW | CropDragMode::ResizeNE => bottom0.clamp(0.0, 1.0),
                    CropDragMode::ResizeSW | CropDragMode::ResizeSE => (1.0 - start.y).clamp(0.0, 1.0),
                    _ => 1.0,
                };
                if adj_h > max_h {
                    adj_h = max_h;
                    w = (adj_h * norm_ratio).clamp(MIN_DIM, 1.0);
                }
                if adj_h < MIN_DIM {
                    adj_h = MIN_DIM.min(max_h);
                    w = (adj_h * norm_ratio).clamp(MIN_DIM, 1.0);
                }
                let max_w = match mode {
                    CropDragMode::ResizeNW | CropDragMode::ResizeSW => right0.clamp(0.0, 1.0),
                    CropDragMode::ResizeNE | CropDragMode::ResizeSE => (1.0 - start.x).clamp(0.0, 1.0),
                    _ => 1.0,
                };
                if w > max_w {
                    w = max_w;
                    adj_h = (w / norm_ratio).clamp(MIN_DIM.min(max_h), max_h);
                }
                let h = adj_h;
                match mode {
                    CropDragMode::ResizeNW => {
                        x0 = (right0 - w).max(0.0);
                        y0 = (bottom0 - h).max(0.0);
                        x1 = right0;
                        y1 = bottom0;
                    }
                    CropDragMode::ResizeNE => {
                        x0 = start.x;
                        y0 = (bottom0 - h).max(0.0);
                        x1 = (start.x + w).min(1.0);
                        y1 = bottom0;
                    }
                    CropDragMode::ResizeSW => {
                        x0 = (right0 - w).max(0.0);
                        y0 = start.y;
                        x1 = right0;
                        y1 = (start.y + h).min(1.0);
                    }
                    CropDragMode::ResizeSE => {
                        x0 = start.x;
                        y0 = start.y;
                        x1 = (start.x + w).min(1.0);
                        y1 = (start.y + h).min(1.0);
                    }
                    _ => unreachable!(),
                }
            }

            next.x = x0.clamp(0.0, 1.0 - MIN_DIM);
            next.y = y0.clamp(0.0, 1.0 - MIN_DIM);
            let max_w = (1.0 - next.x).max(0.0);
            let max_h = (1.0 - next.y).max(0.0);
            next.width = (x1 - x0).clamp(MIN_DIM.min(max_w), max_w);
            next.height = (y1 - y0).clamp(MIN_DIM.min(max_h), max_h);
        }
    }
    next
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
    ImageSequenceFpsChanged {
        item_id: QueueItemId,
        fps: f64,
    },
    WaveformLogScaleChanged(bool),
    ExportGainChanged {
        item_id: QueueItemId,
        gain_db: f64,
    },
}

/// Renders a compact broadcast multi-channel (1–8 ch) dBFS VU meter with peak-hold ticks.
pub(crate) fn render_audio_meter(
    sample: AudioMeterSample,
    channel_count: usize,
    peak_hold_db: &[f32; MAX_METER_CHANNELS],
    mono_font: SharedString,
    _border: Hsla,
    muted: Hsla,
) -> AnyElement {
    let ch_n = channel_count.clamp(1, MAX_METER_CHANNELS);
    let labels = meter_channel_labels(ch_n as u8);
    let bar_h = if ch_n <= 2 {
        6.0
    } else if ch_n <= 4 {
        5.0
    } else {
        4.0
    };
    let row_gap = if ch_n <= 4 { 3.0 } else { 2.0 };
    let label_w = if ch_n == 6 { 24.0 } else { 14.0 };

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
                    .w(px(label_w))
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(muted)
                    .child(label),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(bar_h))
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
                    .w(px(40.0))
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
        .gap(px(row_gap))
        .children((0..ch_n).map(|ch| {
            let lbl = labels.get(ch).copied().unwrap_or("Ch");
            meter_bar(lbl, sample.rms_db(ch), sample.peak_db(ch), peak_hold_db[ch])
        }))
        .into_any_element()
}

/// Renders a compact broadcast stereo L/R dBFS VU meter with peak-hold ticks.
pub(crate) fn render_stereo_audio_meter(
    sample: AudioMeterSample,
    peak_hold_l_db: f32,
    peak_hold_r_db: f32,
    mono_font: SharedString,
    border: Hsla,
    muted: Hsla,
) -> AnyElement {
    let mut holds = [METER_FLOOR_DB; MAX_METER_CHANNELS];
    holds[0] = peak_hold_l_db;
    holds[1] = peak_hold_r_db;
    render_audio_meter(sample, 2, &holds, mono_font, border, muted)
}

/// Renders a studio broadcast vertical multi-channel (1–8 ch) dBFS VU meter designed to sit
/// beside a widescreen video player (matching the viewport height without consuming vertical space).
pub(crate) fn render_vertical_audio_meter(
    sample: AudioMeterSample,
    channel_count: usize,
    peak_hold_db: &[f32; MAX_METER_CHANNELS],
    mono_font: SharedString,
    muted: Hsla,
) -> AnyElement {
    let ch_n = channel_count.clamp(1, MAX_METER_CHANNELS);
    let labels = meter_channel_labels(ch_n as u8);
    let bar_w = if ch_n == 1 {
        14.0
    } else if ch_n == 2 {
        12.0
    } else if ch_n <= 4 {
        10.0
    } else {
        8.0
    };
    let max_hold = (0..ch_n)
        .map(|ch| peak_hold_db[ch])
        .fold(METER_FLOOR_DB, f32::max);
    let top_readout = if max_hold <= METER_FLOOR_DB + 0.5 {
        "-∞".to_string()
    } else {
        format!("{max_hold:+.1}")
    };

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1p5()
        // Top peak dBFS readout
        .child(
            div()
                .text_xs()
                .font_family(mono_font.clone())
                .text_color(if max_hold >= -1.0 {
                    Hsla::from(rgb(0xf87171))
                } else {
                    muted
                })
                .child(top_readout),
        )
        // dB scale + vertical channel bars
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_stretch()
                .gap_1()
                // dB scale ticks (0, -6, -12, -24, -48)
                .child(
                    div()
                        .w(px(20.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .text_size(px(9.0))
                        .font_family(mono_font.clone())
                        .text_color(design::c_rgb(0x63636c))
                        .child("0")
                        .child("-6")
                        .child("-12")
                        .child("-24")
                        .child("-48"),
                )
                .children((0..ch_n).map(|ch| {
                    let lbl = labels.get(ch).copied().unwrap_or("Ch");
                    let rms_db = sample.rms_db(ch);
                    let peak_db = sample.peak_db(ch);
                    let hold_db = peak_hold_db[ch];
                    let rms_frac = db_to_meter_fraction(rms_db);
                    let peak_frac = db_to_meter_fraction(peak_db);
                    let hold_frac = db_to_meter_fraction(hold_db);
                    let fill_color = if peak_db >= -1.0 {
                        rgb(0xef4444)
                    } else if peak_db >= -9.0 {
                        rgb(0xf59e0b)
                    } else {
                        rgb(0x22c55e)
                    };
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .w(px(bar_w))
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
                                            .right_0()
                                            .bottom_0()
                                            .h(relative(peak_frac))
                                            .bg(fill_color)
                                            .opacity(0.42),
                                    )
                                })
                                .when(rms_frac > 0.005, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .bottom_0()
                                            .h(relative(rms_frac))
                                            .bg(fill_color),
                                    )
                                })
                                .when(hold_frac > 0.01, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .bottom(relative(hold_frac.min(0.985)))
                                            .h(px(2.0))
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
                                .text_size(px(9.0))
                                .font_family(mono_font.clone())
                                .text_color(muted)
                                .child(lbl),
                        )
                })),
        )
        .into_any_element()
}

/// Converts a native BGRA8 `MpvFrame` (from `MpvPlayer::render_bgra`) directly into a
/// GPUI `RenderImage` with zero per-pixel channel swapping.
pub fn mpv_bgra_frame_to_render_image(frame: MpvFrame) -> Option<Arc<RenderImage>> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let buf = RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(buf)])))
}

#[derive(Debug, Default)]
pub(crate) struct PendingScrubState {
    /// Latest coalesced seek target `(seconds, exact)`.
    pub(crate) seek: Option<(f64, bool)>,
    /// Deferred pause/resume command applied on the background render thread (never blocks UI).
    pub(crate) set_paused: Option<bool>,
    /// `true` while the user is actively dragging the timeline scrubber or trim handles.
    pub(crate) dragging: bool,
    /// Deferred native macOS `CAMetalLayer` drawable size applied on the render thread when `try_lock()` misses.
    #[cfg(target_os = "macos")]
    pub(crate) surface_size: Option<(u32, u32)>,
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
    native_metal: bool,
    native_layer_suppressed: bool,
    #[cfg(target_os = "macos")]
    metal_host: Option<Rc<MacMetalVideoHost>>,
    init_error: Option<String>,
    current_frame: Option<Arc<RenderImage>>,
    filmstrip: Option<Arc<RenderImage>>,
    waveform: Option<Arc<RenderImage>>,
    audio_meter: Option<AudioMeterTrack>,
    audio_spectrum: Option<AudioSpectrumTrack>,
    session_lufs: Option<Vec<PlaybackLoudnessSnapshot>>,
    show_spectrum: bool,
    show_session_lufs: bool,
    show_audio_meter: bool,
    loop_enabled: bool,
    timecode_mode: TimecodeDisplayMode,
    source_timecode: Option<String>,
    chapters: Vec<Chapter>,
    show_chapters: bool,
    tc_jump_active: bool,
    tc_jump_buffer: String,
    last_screenshot_path: Option<PathBuf>,
    keyframes: KeyframeIndex,
    shortcuts: ShortcutMap,
    muted: bool,
    volume_pct: f64,
    audio_track_count: usize,
    audio_track_labels: Vec<String>,
    audio_track_channels: Vec<u32>,
    selected_audio_track: Option<usize>,
    subtitle_track_count: usize,
    subtitle_track_labels: Vec<String>,
    selected_subtitle_track: Option<usize>,
    open_track_menu: Option<PreviewTrackMenu>,
    show_more_controls: bool,
    timeline_drag: TimelineDragMode,
    pending_scrub: Arc<Mutex<PendingScrubState>>,
    last_drag_target: Option<f64>,
    resume_after_drag: bool,
    gain_dragging: bool,
    load_generation: u64,
    waveform_generation: u64,
    audio_asset_generation: u64,
    waveform_display_zoom: f32,
    crop_editing: bool,
    last_adjustments: Option<MediaAdjustments>,
    crop_drag: Option<(CropDragMode, Point<Pixels>, CropRect)>,
    crop_alt_active: bool,
    display_aspect_ratio: Option<f64>,
    compact_timeline: bool,
    waveform_log_scale: bool,
    apply_gain_to_export: bool,
    export_gain_db: f64,
    loudness_active: bool,
    last_ffmpeg_path: Option<PathBuf>,
    has_alpha: bool,
    is_stream_copy: bool,
    capturing_screenshot: bool,
    is_image_sequence: bool,
    image_sequence_fps: f64,
    playback_source_override: Option<PathBuf>,
    external_audio_path: Option<PathBuf>,
    peak_hold_db: [f32; MAX_METER_CHANNELS],
    timeline_layer: TimelineLayer,
    state: MpvState,
    active_item_id: Option<QueueItemId>,
    loaded_file: Option<PathBuf>,
    source_fps: f64,
    source_dimensions: Option<(u32, u32)>,
    trim: TrimPlan,
    crop: Option<CropRect>,
    /// Tracks the latest painted bounds of the filmstrip timeline for accurate click/drag.
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Tracks the latest painted bounds of the video viewport for interactive crop dragging.
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    _poll_task: Option<Task<()>>,
}

impl EventEmitter<MpvPreviewEvent> for MpvPreviewView {}

impl MpvPreviewView {
    pub fn new(window: &Window, cx: &mut Context<Self>) -> Self {
        #[cfg(target_os = "macos")]
        let (metal_host, player_res) = {
            if let Some(host) = MacMetalVideoHost::attach(window, LayerPlacement::Above, 10.0, true)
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
        let player_res = {
            let _ = window;
            MpvPlayer::new()
        };

        let native_metal = player_res
            .as_ref()
            .map(|p| p.is_native_metal())
            .unwrap_or(false);
        let (player, init_error) = match player_res {
            Ok(p) => (Some(Arc::new(Mutex::new(p))), None),
            Err(e) => (None, Some(e.to_string())),
        };

        Self {
            focus_handle: cx.focus_handle(),
            player,
            native_metal,
            native_layer_suppressed: false,
            #[cfg(target_os = "macos")]
            metal_host,
            init_error,
            current_frame: None,
            filmstrip: None,
            waveform: None,
            audio_meter: None,
            audio_spectrum: None,
            session_lufs: None,
            show_spectrum: false,
            show_session_lufs: false,
            show_audio_meter: true,
            loop_enabled: true,
            timecode_mode: TimecodeDisplayMode::Smpte,
            source_timecode: None,
            chapters: Vec::new(),
            show_chapters: true,
            tc_jump_active: false,
            tc_jump_buffer: String::new(),
            last_screenshot_path: None,
            keyframes: KeyframeIndex::default(),
            shortcuts: ShortcutMap::default(),
            muted: false,
            volume_pct: 100.0,
            audio_track_count: 0,
            audio_track_labels: Vec::new(),
            audio_track_channels: Vec::new(),
            selected_audio_track: None,
            subtitle_track_count: 0,
            subtitle_track_labels: Vec::new(),
            selected_subtitle_track: None,
            open_track_menu: None,
            show_more_controls: false,
            timeline_drag: TimelineDragMode::None,
            pending_scrub: Arc::new(Mutex::new(PendingScrubState::default())),
            last_drag_target: None,
            resume_after_drag: false,
            gain_dragging: false,
            load_generation: 0,
            waveform_generation: 0,
            audio_asset_generation: 0,
            waveform_display_zoom: 1.0,
            crop_editing: false,
            last_adjustments: None,
            crop_drag: None,
            crop_alt_active: false,
            display_aspect_ratio: None,
            compact_timeline: false,
            waveform_log_scale: false,
            apply_gain_to_export: false,
            export_gain_db: 0.0,
            loudness_active: false,
            last_ffmpeg_path: None,
            has_alpha: false,
            is_stream_copy: false,
            capturing_screenshot: false,
            is_image_sequence: false,
            image_sequence_fps: 25.0,
            playback_source_override: None,
            external_audio_path: None,
            peak_hold_db: [METER_FLOOR_DB; MAX_METER_CHANNELS],
            timeline_layer: TimelineLayer::Both,
            state: MpvState::default(),
            active_item_id: None,
            loaded_file: None,
            source_fps: 25.0,
            source_dimensions: None,
            trim: TrimPlan::default(),
            crop: None,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            _poll_task: None,
        }
    }

    pub fn is_available(&self) -> bool {
        self.player.is_some()
    }

    pub fn active_item_id(&self) -> Option<QueueItemId> {
        self.active_item_id
    }

    pub fn is_native_metal(&self) -> bool {
        self.native_metal
    }

    /// Temporarily suppresses the native macOS Metal layer when a higher-z modal/popover opens
    /// above the preview sheet. Never unhides prematurely before `sync_bounds` re-applies the
    /// painted viewport frame, preventing stale `(0, 0)` offsets after close/re-open.
    pub fn set_native_layer_suppressed(&mut self, suppressed: bool, cx: &mut Context<Self>) {
        if self.native_layer_suppressed == suppressed {
            return;
        }
        self.native_layer_suppressed = suppressed;
        #[cfg(target_os = "macos")]
        if let Some(host) = &self.metal_host {
            if suppressed {
                host.set_hidden(true);
            } else {
                host.invalidate_bounds();
            }
        }
        cx.notify();
    }

    pub fn set_media_context(
        &mut self,
        source_timecode: Option<String>,
        chapters: Vec<Chapter>,
        cx: &mut Context<Self>,
    ) {
        self.source_timecode = source_timecode;
        self.chapters = chapters;
        cx.notify();
    }

    pub fn set_shortcuts(&mut self, shortcuts: ShortcutMap) {
        self.shortcuts = shortcuts;
    }

    pub fn set_preferred_timecode_mode(
        &mut self,
        mode: amc_core::PlayerTimecodeDisplayMode,
        cx: &mut Context<Self>,
    ) {
        self.timecode_mode = TimecodeDisplayMode::from_setting(mode);
        cx.notify();
    }

    pub fn set_last_screenshot_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.capturing_screenshot = false;
        self.last_screenshot_path = Some(path);
        cx.notify();
    }

    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    pub fn set_waveform_log_scale(&mut self, log_scale: bool, cx: &mut Context<Self>) {
        if self.waveform_log_scale == log_scale {
            return;
        }
        self.waveform_log_scale = log_scale;
        self.reextract_waveform(cx);
        cx.notify();
    }

    pub fn set_export_gain_state(
        &mut self,
        gain_db: f64,
        loudness_active: bool,
        cx: &mut Context<Self>,
    ) {
        self.export_gain_db = gain_db.clamp(-24.0, 12.0);
        self.apply_gain_to_export = !loudness_active && self.export_gain_db.abs() > 0.05;
        self.loudness_active = loudness_active;
        self.sync_mpv_export_gain();
        cx.notify();
    }

    fn sync_mpv_export_gain(&self) {
        let gain_db = if self.apply_gain_to_export && !self.loudness_active {
            self.export_gain_db.clamp(-24.0, 12.0)
        } else {
            0.0
        };
        if let Some(player) = &self.player
            && let Ok(p) = player.lock()
        {
            let _ = p.set_volume(self.volume_pct);
            let _ = p.set_volume_gain(gain_db);
        }
    }

    /// Returns the 0-based FFmpeg audio stream index and real channel count for the currently
    /// selected audio track, or `None` when audio is explicitly set to "Off" (`Some(0)`).
    fn active_audio_stream_and_channels(&self) -> Option<(Option<usize>, u32)> {
        if self.selected_audio_track == Some(0) {
            return None;
        }
        let stream_idx = self.selected_audio_track.and_then(|n| n.checked_sub(1));
        let lookup_idx = stream_idx.unwrap_or(0);
        let ch = self
            .audio_track_channels
            .get(lookup_idx)
            .copied()
            .unwrap_or(2)
            .clamp(1, MAX_METER_CHANNELS as u32);
        Some((stream_idx, ch))
    }

    fn reextract_waveform(&mut self, cx: &mut Context<Self>) {
        let (Some(ff_wave), Some(clip_wave), Some(item_id)) = (
            self.last_ffmpeg_path.clone(),
            self.loaded_file.clone(),
            self.active_item_id,
        ) else {
            return;
        };
        let Some((audio_stream_index, channels)) = self.active_audio_stream_and_channels() else {
            self.waveform_generation = self.waveform_generation.wrapping_add(1);
            self.waveform = None;
            cx.notify();
            return;
        };
        let log_scale = self.waveform_log_scale;
        let gain_scale = if self.apply_gain_to_export && !self.loudness_active {
            10.0_f64.powf(self.export_gain_db / 20.0).clamp(0.1, 8.0) as f32
        } else {
            self.waveform_display_zoom.clamp(1.0, 16.0)
        };
        self.waveform_generation = self.waveform_generation.wrapping_add(1);
        let expected_wave_gen = self.waveform_generation;
        let wave_h = if channels <= 2 {
            48
        } else if channels <= 4 {
            64
        } else {
            84
        };
        cx.spawn(async move |this, cx| {
            let wave = cx
                .background_executor()
                .spawn(async move {
                    extract_waveform_png_for_stream_channels(
                        &ff_wave,
                        &clip_wave,
                        audio_stream_index,
                        channels,
                        760,
                        wave_h,
                        log_scale,
                        gain_scale,
                    )
                    .ok()
                    .and_then(|png| png_bytes_to_render_image(&png))
                })
                .await;
            if let Some(img) = wave {
                let _ = this.update(cx, |view, cx| {
                    if view.active_item_id == Some(item_id)
                        && view.waveform_generation == expected_wave_gen
                    {
                        view.waveform = Some(img);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Re-extracts multi-channel waveform, multi-channel audio meter, FFT spectrum, and playback
    /// LUFS timeline for the currently selected audio stream (Swift `PreviewPlayerController` parity).
    fn reextract_audio_assets(&mut self, cx: &mut Context<Self>) {
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
        self.reextract_waveform(cx);
        let (Some(ffmpeg), Some(clip_path), Some(item_id)) = (
            self.last_ffmpeg_path.clone(),
            self.loaded_file.clone(),
            self.active_item_id,
        ) else {
            return;
        };
        self.audio_asset_generation = self.audio_asset_generation.wrapping_add(1);
        let expected_audio_gen = self.audio_asset_generation;
        let Some((audio_stream_index, channels)) = self.active_audio_stream_and_channels() else {
            self.audio_meter = None;
            self.audio_spectrum = None;
            self.session_lufs = None;
            cx.notify();
            return;
        };

        let ff_meter = ffmpeg.clone();
        let path_meter = clip_path.clone();
        cx.spawn(async move |this, cx| {
            let track = cx
                .background_executor()
                .spawn(async move {
                    extract_audio_meter_track_for_stream(
                        &ff_meter,
                        &path_meter,
                        audio_stream_index,
                        Some(channels),
                        50,
                    )
                    .ok()
                })
                .await;
            if let Some(meter) = track {
                let _ = this.update(cx, |view, cx| {
                    if view.active_item_id == Some(item_id)
                        && view.audio_asset_generation == expected_audio_gen
                    {
                        view.audio_meter = Some(meter);
                        view.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
                        cx.notify();
                    }
                });
            }
        })
        .detach();

        let ff_spec = ffmpeg.clone();
        let path_spec = clip_path.clone();
        cx.spawn(async move |this, cx| {
            let spec = cx
                .background_executor()
                .spawn(async move {
                    extract_audio_spectrum_track_for_stream(
                        &ff_spec,
                        &path_spec,
                        audio_stream_index,
                        SPECTRUM_BANDS,
                        15.0,
                    )
                    .ok()
                })
                .await;
            if let Some(spectrum) = spec {
                let _ = this.update(cx, |view, cx| {
                    if view.active_item_id == Some(item_id)
                        && view.audio_asset_generation == expected_audio_gen
                    {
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
                    extract_playback_lufs_timeline_for_stream(
                        &ffmpeg,
                        &clip_path,
                        audio_stream_index,
                        Some(channels),
                    )
                    .ok()
                })
                .await;
            if let Some(timeline) = lufs {
                let _ = this.update(cx, |view, cx| {
                    if view.active_item_id == Some(item_id)
                        && view.audio_asset_generation == expected_audio_gen
                    {
                        view.session_lufs = Some(timeline);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn set_track_labels(
        &mut self,
        audio_labels: Vec<String>,
        subtitle_labels: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.audio_track_labels = audio_labels;
        self.subtitle_track_labels = subtitle_labels;
        self.open_track_menu = None;
        cx.notify();
    }

    pub fn set_audio_track_channels(&mut self, channels: Vec<u32>, cx: &mut Context<Self>) {
        self.audio_track_channels = channels;
        cx.notify();
    }

    pub fn set_display_aspect_ratio(&mut self, dar: Option<f64>, cx: &mut Context<Self>) {
        self.display_aspect_ratio = dar.filter(|v| v.is_finite() && *v > 0.1 && *v < 10.0);
        cx.notify();
    }

    fn select_audio_track(&mut self, track: Option<usize>, cx: &mut Context<Self>) {
        self.selected_audio_track = track;
        self.open_track_menu = None;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_audio_track(track);
        }
        self.reextract_audio_assets(cx);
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
        cx.notify();
    }

    fn retry_mpv_load(&mut self, cx: &mut Context<Self>) {
        self.init_error = None;
        let path = self.loaded_file.clone();
        if self.player.is_none() {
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
                Ok(p) => {
                    self.native_metal = p.is_native_metal();
                    #[cfg(target_os = "macos")]
                    if !self.native_metal
                        && let Some(host) = self.metal_host.take()
                    {
                        host.set_hidden(true);
                    }
                    self.player = Some(Arc::new(Mutex::new(p)));
                    self.start_render_loop(cx);
                }
                Err(e) => {
                    self.init_error = Some(e.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        if let (Some(player), Some(clip)) = (&self.player, path)
            && let Ok(mut guard) = player.lock()
        {
            let target_path = self.playback_source_override.as_deref().unwrap_or(&clip);
            let mf_fps = self.is_image_sequence.then_some(self.image_sequence_fps);
            if let Err(err) = guard.load_media_at_paused(
                target_path,
                self.trim.start,
                mf_fps,
                self.external_audio_path.as_deref(),
                true,
            ) {
                self.init_error = Some(err.to_string());
            } else {
                let _ = guard.set_volume(self.volume_pct);
                let _ = guard.set_muted(self.muted);
                if let Some(adj) = &self.last_adjustments {
                    guard.apply_media_adjustments(adj);
                }
            }
        }
        cx.notify();
    }

    pub fn set_capturing_screenshot(&mut self, capturing: bool, cx: &mut Context<Self>) {
        self.capturing_screenshot = capturing;
        cx.notify();
    }

    pub fn set_sequence_media(
        &mut self,
        mf_url: Option<PathBuf>,
        fps: Option<f64>,
        external_audio: Option<PathBuf>,
    ) {
        self.playback_source_override = mf_url;
        self.external_audio_path = external_audio;
        if let Some(f) = fps.filter(|v| v.is_finite() && *v > 0.0) {
            self.is_image_sequence = true;
            self.image_sequence_fps = f.clamp(1.0, 240.0);
        } else {
            self.is_image_sequence = false;
        }
    }

    pub fn set_preview_flags(
        &mut self,
        has_alpha: bool,
        is_stream_copy: bool,
        is_image_sequence: bool,
        image_sequence_fps: f64,
        cx: &mut Context<Self>,
    ) {
        self.has_alpha = has_alpha;
        self.is_stream_copy = is_stream_copy;
        self.is_image_sequence = is_image_sequence;
        self.image_sequence_fps = image_sequence_fps.clamp(1.0, 240.0);
        cx.notify();
    }

    pub fn current_position_secs(&self) -> f64 {
        self.state.position.max(0.0)
    }

    pub fn sync_adjustments(&mut self, adjustments: Option<&MediaAdjustments>) {
        self.last_adjustments = adjustments.cloned();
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
        self.load_item_at(
            item_id,
            path,
            fps,
            dimensions,
            duration,
            trim,
            crop,
            ffmpeg_path,
            ffprobe_path,
            None,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load_item_at(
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
        initial_seek_secs: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.active_item_id = Some(item_id);
        self.loaded_file = Some(path.to_path_buf());
        self.capturing_screenshot = false;
        self.source_fps = fps.filter(|f| f.is_finite() && *f > 0.0).unwrap_or(25.0);
        self.source_dimensions = dimensions;
        self.trim = trim.clone();
        self.crop = crop;
        self.timeline_drag = TimelineDragMode::None;
        self.last_drag_target = None;
        self.resume_after_drag = false;
        if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.seek = None;
            pending.set_paused = None;
            pending.dragging = false;
        }
        self.current_frame = None;
        self.filmstrip = None;
        self.waveform = None;
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.keyframes = KeyframeIndex::default();
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
        self.open_track_menu = None;
        let start_pos = initial_seek_secs
            .filter(|t| t.is_finite() && *t >= 0.0)
            .or(trim.start);
        self.state = MpvState {
            position: start_pos.unwrap_or(0.0),
            duration: duration.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0),
            ..Default::default()
        };

        if self.player.is_some() && self._poll_task.is_none() {
            self.start_render_loop(cx);
        }
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let target_path = self.playback_source_override.as_deref().unwrap_or(path);
            let mf_fps = self.is_image_sequence.then_some(self.image_sequence_fps);
            if let Err(err) = guard.load_media_at_paused(
                target_path,
                start_pos,
                mf_fps,
                self.external_audio_path.as_deref(),
                true,
            ) {
                tracing::warn!("libmpv load_media_at failed: {err}");
                self.init_error = Some(err.to_string());
            } else {
                self.init_error = None;
                if self.loop_enabled {
                    let _ = guard.set_ab_loop(trim.start, trim.end);
                } else {
                    let _ = guard.set_ab_loop(None, None);
                }
            }
        }

        // Generate filmstrip & audio waveform asynchronously on background threads (generation-guarded
        // so rapid clip stepping discards stale extractions instead of queuing redundant UI updates).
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
                        if view.load_generation == generation && view.active_item_id == Some(item_id) {
                            view.filmstrip = Some(img);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();

            let clip_wave = path.to_path_buf();
            let ff_wave = ffmpeg.clone();
            self.last_ffmpeg_path = Some(ffmpeg.clone());
            let wave_log_scale = self.waveform_log_scale;
            let wave_zoom = self.waveform_display_zoom;
            let initial_channels = self
                .audio_track_channels
                .first()
                .copied()
                .unwrap_or(2)
                .clamp(1, MAX_METER_CHANNELS as u32);
            let wave_h = if initial_channels <= 2 {
                48
            } else if initial_channels <= 4 {
                64
            } else {
                84
            };
            cx.spawn(async move |this, cx| {
                let wave = cx
                    .background_executor()
                    .spawn(async move {
                        extract_waveform_png_for_stream_channels(
                            &ff_wave,
                            &clip_wave,
                            None,
                            initial_channels,
                            760,
                            wave_h,
                            wave_log_scale,
                            wave_zoom,
                        )
                        .ok()
                        .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;

                if let Some(img) = wave {
                    let _ = this.update(cx, |view, cx| {
                        if view.load_generation == generation && view.active_item_id == Some(item_id) {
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
                        extract_audio_meter_track_for_stream(
                            &ffmpeg,
                            &clip_meter,
                            None,
                            Some(initial_channels),
                            50,
                        )
                        .ok()
                    })
                    .await;

                if let Some(meter) = track {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id)
                            && view.load_generation == generation
                        {
                            view.audio_meter = Some(meter);
                            view.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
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
                        extract_audio_spectrum_track_for_stream(
                            &ffmpeg_spec,
                            &clip_spec,
                            None,
                            SPECTRUM_BANDS,
                            15.0,
                        )
                        .ok()
                    })
                    .await;

                if let Some(spectrum) = spec {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id)
                            && view.load_generation == generation
                        {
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
                        extract_playback_lufs_timeline_for_stream(
                            &ffmpeg_lufs,
                            &clip_lufs,
                            None,
                            Some(initial_channels),
                        )
                        .ok()
                    })
                    .await;

                if let Some(timeline) = lufs {
                    let _ = this.update(cx, |view, cx| {
                        if view.active_item_id == Some(item_id)
                            && view.load_generation == generation
                        {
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
            if self.loop_enabled {
                let _ = guard.set_ab_loop(trim.start, trim.end);
            } else {
                let _ = guard.set_ab_loop(None, None);
            }
        }
        cx.notify();
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.loop_enabled = !self.loop_enabled;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            if self.loop_enabled {
                let _ = guard.set_ab_loop(self.trim.start, self.trim.end);
            } else {
                let _ = guard.set_ab_loop(None, None);
            }
        }
        cx.notify();
    }

    fn begin_timeline_drag(&mut self, mode: TimelineDragMode) {
        if self.timeline_drag == TimelineDragMode::None && !self.state.paused {
            self.resume_after_drag = true;
            self.state.paused = true;
            if let Ok(mut pending) = self.pending_scrub.lock() {
                pending.set_paused = Some(true);
                pending.dragging = true;
            }
        } else if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.dragging = true;
        }
        self.timeline_drag = mode;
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

    fn finish_timeline_drag(&mut self, cx: &mut Context<Self>) {
        let mode = self.timeline_drag;
        self.timeline_drag = TimelineDragMode::None;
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
        ) && let Some(item_id) = self.active_item_id
        {
            let trim = self.trim.clone();
            self.apply_trim(item_id, trim, cx);
        } else {
            cx.notify();
        }
    }

    fn update_timeline_drag(&mut self, rel_frac: f64, cx: &mut Context<Self>) {
        let dur = self.state.duration.max(0.0);
        if dur <= 0.0 {
            return;
        }
        let target = (rel_frac.clamp(0.0, 1.0)) * dur;
        match self.timeline_drag {
            TimelineDragMode::None => {}
            TimelineDragMode::Scrub => {
                self.last_drag_target = Some(target);
                self.queue_seek(target, false, cx);
            }
            TimelineDragMode::TrimIn => {
                let eff_out = self.trim.end.unwrap_or(dur);
                let new_in = target.clamp(0.0, (eff_out - 0.1).max(0.0));
                self.trim.start = if new_in <= 0.02 { None } else { Some(new_in) };
                self.last_drag_target = Some(new_in);
                self.queue_seek(new_in, false, cx);
            }
            TimelineDragMode::TrimOut => {
                let eff_in = self.trim.start.unwrap_or(0.0);
                let new_out = target.clamp((eff_in + 0.1).min(dur), dur);
                self.trim.end = if new_out >= dur - 0.02 {
                    None
                } else {
                    Some(new_out)
                };
                self.last_drag_target = Some(new_out);
                self.queue_seek(new_out, false, cx);
            }
            TimelineDragMode::PaintRange { anchor_secs } => {
                let (lo, hi) = if target >= anchor_secs {
                    (anchor_secs, target.max((anchor_secs + 0.1).min(dur)))
                } else {
                    (target.min((anchor_secs - 0.1).max(0.0)), anchor_secs)
                };
                self.trim.start = if lo <= 0.02 { None } else { Some(lo) };
                self.trim.end = if hi >= dur - 0.02 { None } else { Some(hi) };
                self.last_drag_target = Some(target);
                self.queue_seek(target, false, cx);
            }
            TimelineDragMode::SlideWindow {
                anchor_secs,
                orig_start,
                orig_end,
            } => {
                let min_span = 0.1_f64.min(dur);
                let span = (orig_end - orig_start).clamp(min_span, dur);
                let delta = target - anchor_secs;
                let new_start = (orig_start + delta).clamp(0.0, (dur - span).max(0.0));
                let new_end = (new_start + span).min(dur);
                self.trim.start = if new_start <= 0.02 {
                    None
                } else {
                    Some(new_start)
                };
                self.trim.end = if new_end >= dur - 0.02 {
                    None
                } else {
                    Some(new_end)
                };
                self.last_drag_target = Some(new_start);
                self.queue_seek(new_start, false, cx);
            }
            TimelineDragMode::SymmetricTrim { center_secs } => {
                let max_half = center_secs.min(dur - center_secs).max(0.05);
                let half = (target - center_secs).abs().clamp(0.05, max_half);
                let new_in = (center_secs - half).clamp(0.0, dur);
                let new_out = (center_secs + half).clamp((new_in + 0.1).min(dur), dur);
                self.trim.start = if new_in <= 0.02 { None } else { Some(new_in) };
                self.trim.end = if new_out >= dur - 0.02 {
                    None
                } else {
                    Some(new_out)
                };
                self.last_drag_target = Some(target);
                self.queue_seek(target, false, cx);
            }
        }
    }

    fn activate_freeform_crop(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let next = match self.crop.clone() {
            Some(mut c) if !c.is_full_frame() => {
                c.preset = None;
                Some(c)
            }
            _ => Some(CropRect {
                x: 0.1,
                y: 0.1,
                width: 0.8,
                height: 0.8,
                preset: None,
            }),
        };
        self.crop = next.clone();
        self.crop_editing = next.is_some();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn picture_rect_in_viewport(&self, vp_w: f32, vp_h: f32) -> (f32, f32, f32, f32) {
        let (src_w, src_h) = self.source_dimensions.unwrap_or((1920, 1080));
        let src_aspect = self
            .display_aspect_ratio
            .map(|d| d as f32)
            .unwrap_or_else(|| (src_w.max(1) as f32) / (src_h.max(1) as f32));
        let vp_aspect = vp_w.max(1.0) / vp_h.max(1.0);
        let (pic_w, pic_h) = if src_aspect > vp_aspect {
            (vp_w, vp_w / src_aspect)
        } else {
            (vp_h * src_aspect, vp_h)
        };
        let pic_x = (vp_w - pic_w) * 0.5;
        let pic_y = (vp_h - pic_h) * 0.5;
        (pic_x, pic_y, pic_w.max(1.0), pic_h.max(1.0))
    }

    fn finish_crop_drag(&mut self, cx: &mut Context<Self>) {
        self.crop_alt_active = false;
        if self.crop_drag.take().is_some()
            && let Some(item_id) = self.active_item_id
        {
            let crop = self.crop.clone().filter(|c| !c.is_full_frame());
            self.crop = crop.clone();
            cx.emit(MpvPreviewEvent::CropChanged { item_id, crop });
            cx.notify();
        }
    }

    /// Stops playback and unloads the currently loaded clip (e.g. when deleted or queue cleared).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(host) = &self.metal_host {
            host.set_hidden(true);
        }
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_paused(true);
            let _ = guard.stop();
        }
        self._poll_task = None;
        self.active_item_id = None;
        self.loaded_file = None;
        self.capturing_screenshot = false;
        self.timeline_drag = TimelineDragMode::None;
        self.last_drag_target = None;
        self.resume_after_drag = false;
        if let Ok(mut pending) = self.pending_scrub.lock() {
            pending.seek = None;
            pending.set_paused = None;
            pending.dragging = false;
        }
        self.current_frame = None;
        self.filmstrip = None;
        self.waveform = None;
        self.keyframes = KeyframeIndex::default();
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.trim = TrimPlan::default();
        self.crop = None;
        self.crop_editing = false;
        self.show_more_controls = false;
        self.open_track_menu = None;
        self.state = MpvState::default();
        self.audio_track_count = 0;
        self.audio_track_labels.clear();
        self.audio_track_channels.clear();
        self.subtitle_track_count = 0;
        self.subtitle_track_labels.clear();
        self.selected_audio_track = None;
        self.selected_subtitle_track = None;
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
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
        self.queue_seek(secs, true, cx);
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
            if self.loop_enabled {
                let _ = guard.set_ab_loop(trim.start, trim.end);
            } else {
                let _ = guard.set_ab_loop(None, None);
            }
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
        self.crop_editing = next.is_some();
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
        if self.loop_enabled
            && let Some(player) = &self.player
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
        self.crop_editing = next.is_some();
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
        self.crop_editing = next.is_some();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    fn clear_trim_in(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let mut next = self.trim.clone();
        next.start = None;
        self.apply_trim(item_id, next, cx);
    }

    fn clear_trim_out(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let mut next = self.trim.clone();
        next.end = None;
        self.apply_trim(item_id, next, cx);
    }

    fn adjust_crop_pixels(&mut self, dx_px: i32, dy_px: i32, dw_px: i32, dh_px: i32, cx: &mut Context<Self>) {
        let (sw, sh) = self.source_dimensions.unwrap_or((1920, 1080));
        let sw_f = sw.max(1) as f64;
        let sh_f = sh.max(1) as f64;
        let mut rect = self.crop.clone().unwrap_or_else(CropRect::full_frame);
        rect.x = (rect.x + dx_px as f64 / sw_f).clamp(0.0, (1.0 - rect.width).max(0.0));
        rect.y = (rect.y + dy_px as f64 / sh_f).clamp(0.0, (1.0 - rect.height).max(0.0));
        // Preserve active aspect-ratio lock when nudging a single axis (Swift CropControlsView parity).
        let locked_ratio = rect.preset.and_then(|p| p.ratio());
        let max_w = (1.0 - rect.x).max(0.0);
        let max_h = (1.0 - rect.y).max(0.0);
        let min_w = 0.08_f64.min(max_w);
        let min_h = 0.08_f64.min(max_h);
        if let Some(ratio) = locked_ratio
            && (dw_px != 0) ^ (dh_px != 0)
        {
            if dw_px != 0 {
                let mut new_w_px =
                    (rect.width * sw_f + dw_px as f64).clamp(sw_f * min_w, sw_f * max_w);
                let mut new_h_px = new_w_px / ratio;
                if new_h_px > sh_f * max_h {
                    new_h_px = sh_f * max_h;
                    new_w_px = new_h_px * ratio;
                }
                rect.width = (new_w_px / sw_f).clamp(min_w, max_w);
                rect.height = (new_h_px / sh_f).clamp(min_h, max_h);
            } else {
                let mut new_h_px =
                    (rect.height * sh_f + dh_px as f64).clamp(sh_f * min_h, sh_f * max_h);
                let mut new_w_px = new_h_px * ratio;
                if new_w_px > sw_f * max_w {
                    new_w_px = sw_f * max_w;
                    new_h_px = new_w_px / ratio;
                }
                rect.width = (new_w_px / sw_f).clamp(min_w, max_w);
                rect.height = (new_h_px / sh_f).clamp(min_h, max_h);
            }
        } else {
            rect.width = (rect.width + dw_px as f64 / sw_f).clamp(min_w, max_w);
            rect.height = (rect.height + dh_px as f64 / sh_f).clamp(min_h, max_h);
            if dw_px != 0 || dh_px != 0 {
                rect.preset = None;
            }
        }
        self.crop = Some(rect.clone());
        if let Some(item_id) = self.active_item_id {
            cx.emit(MpvPreviewEvent::CropChanged {
                item_id,
                crop: Some(rect),
            });
        }
        cx.notify();
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let primary = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let alt = event.keystroke.modifiers.alt;
        let shift = event.keystroke.modifiers.shift;

        // Editable timecode jump capture mode (SwiftUI PreviewTrimControls parity)
        if self.tc_jump_active {
            let key = event.keystroke.key.as_str();
            match key {
                "escape" => {
                    self.tc_jump_active = false;
                    self.tc_jump_buffer.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "enter" | "return" => {
                    let expr = self.tc_jump_buffer.trim().to_string();
                    self.tc_jump_active = false;
                    self.tc_jump_buffer.clear();
                    if let Some(target) = parse_timecode_jump(
                        &expr,
                        self.state.position,
                        self.state.duration,
                        self.source_fps,
                        self.source_timecode.as_deref(),
                    ) {
                        self.seek_absolute(target, cx);
                    } else {
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    self.tc_jump_buffer.pop();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    if let Some(ch) = event.keystroke.key_char.as_deref()
                        && ch.len() == 1
                        && ch.chars().all(|c| {
                            c.is_ascii_digit() || matches!(c, ':' | ';' | '+' | '-' | '.' | 'f' | 'F')
                        })
                    {
                        self.tc_jump_buffer.push_str(ch);
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                }
            }
            cx.stop_propagation();
            return;
        }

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
                ShortcutCommand::PreviewStepBack10 => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    self.seek_absolute((self.state.position - step).max(0.0), cx);
                }
                ShortcutCommand::PreviewStepForward10 => {
                    let step = 10.0 / self.source_fps.max(1.0);
                    let dur = self.state.duration.max(0.0);
                    self.seek_absolute((self.state.position + step).min(dur), cx);
                }
                ShortcutCommand::PreviewSetIn => self.set_trim_in(cx),
                ShortcutCommand::PreviewSetOut => self.set_trim_out(cx),
                ShortcutCommand::PreviewClearIn => self.clear_trim_in(cx),
                ShortcutCommand::PreviewClearOut => self.clear_trim_out(cx),
                ShortcutCommand::PreviewClearTrim => self.clear_trim(cx),
                ShortcutCommand::PreviewJumpToIn => {
                    self.seek_absolute(self.trim.start.unwrap_or(0.0), cx);
                }
                ShortcutCommand::PreviewJumpToOut => {
                    let target = self.trim.end.unwrap_or(self.state.duration);
                    self.seek_absolute(target, cx);
                }
                ShortcutCommand::PreviewShuttleReverse => self.shuttle_jkl(-1, cx),
                ShortcutCommand::PreviewShuttlePause => self.shuttle_jkl(0, cx),
                ShortcutCommand::PreviewShuttleForward => self.shuttle_jkl(1, cx),
                ShortcutCommand::PreviewSlowReverse => self.set_slow_shuttle(-0.5, cx),
                ShortcutCommand::PreviewSlowForward => self.set_slow_shuttle(0.5, cx),
                ShortcutCommand::PreviewToggleLoop => self.toggle_loop(cx),
                ShortcutCommand::PreviewCycleTimecode => {
                    self.timecode_mode = self.timecode_mode.next();
                    cx.notify();
                }
                ShortcutCommand::PreviewJumpTimecode => {
                    self.tc_jump_active = !self.tc_jump_active;
                    self.tc_jump_buffer.clear();
                    cx.notify();
                }
                ShortcutCommand::PreviewToggleCropMode => {
                    if self.crop.is_some() {
                        self.crop_editing = !self.crop_editing;
                        cx.notify();
                    } else {
                        self.crop_editing = true;
                        self.select_crop_aspect(CropAspectPreset::Ratio16x9, cx);
                    }
                }
                ShortcutCommand::PreviewResetCrop => {
                    if let Some(item_id) = self.active_item_id
                        && self.crop.is_some()
                    {
                        self.crop = None;
                        self.crop_editing = false;
                        cx.emit(MpvPreviewEvent::CropChanged {
                            item_id,
                            crop: None,
                        });
                        cx.notify();
                    }
                }
                ShortcutCommand::PreviewPrevKeyframe => self.jump_prev_keyframe(cx),
                ShortcutCommand::PreviewNextKeyframe => self.jump_next_keyframe(cx),
                ShortcutCommand::PreviewSnapTrimKeyframes => self.snap_trim_to_keyframes(cx),
                ShortcutCommand::PreviewScreenshot => {
                    if let Some(item_id) = self.active_item_id {
                        self.capturing_screenshot = true;
                        cx.emit(MpvPreviewEvent::TakeScreenshot {
                            item_id,
                            timestamp_secs: self.state.position.max(0.0),
                        });
                        cx.notify();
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

        if primary && !alt && !shift {
            let nk = amc_core::normalize_key(&event.keystroke.key);
            if nk == "a" {
                self.show_audio_meter = !self.show_audio_meter;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            // SwiftUI CropControlsView: Ctrl/Cmd+0 resets crop, Ctrl/Cmd+1..7 selects aspect preset
            if self.crop.is_some() {
                if nk == "0" {
                    if let Some(item_id) = self.active_item_id {
                        self.crop = None;
                        self.crop_editing = false;
                        cx.emit(MpvPreviewEvent::CropChanged {
                            item_id,
                            crop: None,
                        });
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                if let Ok(digit) = nk.parse::<usize>()
                    && (1..=CropAspectPreset::ALL.len()).contains(&digit)
                {
                    self.select_crop_aspect(CropAspectPreset::ALL[digit - 1], cx);
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if primary || alt {
            return;
        }
        let norm_key = amc_core::normalize_key(&event.keystroke.key);
        match norm_key.as_str() {
            "=" | "+" if self.crop.is_some() => {
                self.scale_crop(1.06, cx);
            }
            "-" if self.crop.is_some() => {
                self.scale_crop(0.94, cx);
            }
            "left" if shift => {
                let step = 10.0 / self.source_fps.max(1.0);
                self.seek_absolute((self.state.position - step).max(0.0), cx);
            }
            "right" if shift => {
                let step = 10.0 / self.source_fps.max(1.0);
                let dur = self.state.duration.max(0.0);
                self.seek_absolute((self.state.position + step).min(dur), cx);
            }
            // SwiftUI PreviewPlayerView: Up steps -10 frames, Down steps +10 frames
            "up" => {
                let step = 10.0 / self.source_fps.max(1.0);
                self.seek_absolute((self.state.position - step).max(0.0), cx);
            }
            "down" => {
                let step = 10.0 / self.source_fps.max(1.0);
                let dur = self.state.duration.max(0.0);
                self.seek_absolute((self.state.position + step).min(dur), cx);
            }
            "home" => self.seek_absolute(self.trim.start.unwrap_or(0.0), cx),
            "end" => {
                let target = self.trim.end.unwrap_or(self.state.duration);
                self.seek_absolute(target, cx);
            }
            _ => {
                // Zero-friction direct timecode typing (SwiftUI PreviewTrimControls parity)
                if let Some(ch) = event.keystroke.key_char.as_deref()
                    && ch.len() == 1
                    && ch
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ':' | ';'))
                    && !(self.crop.is_some() && matches!(ch, "+" | "-"))
                {
                    self.tc_jump_active = true;
                    self.tc_jump_buffer = ch.to_string();
                    cx.notify();
                    cx.stop_propagation();
                }
                return;
            }
        }
        cx.stop_propagation();
    }

    /// Progressive slow shuttle stepping `[0.75, 0.5, 0.25, 0.1]` (Swift `PreviewPlayerController.swift`).
    fn set_slow_shuttle(&mut self, rate_dir: f64, cx: &mut Context<Self>) {
        const SLOW_STEPS: [f64; 4] = [0.75, 0.5, 0.25, 0.1];
        let reverse = rate_dir < 0.0;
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
        cx.notify();
    }

    fn start_render_loop(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.player.clone() else {
            return;
        };
        let pending_scrub = self.pending_scrub.clone();

        let task = cx.spawn(async move |this, cx| {
            let mut seek_in_flight: Option<std::time::Instant> = None;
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

                let player_bg = player.clone();
                let scrub_bg = pending_scrub.clone();
                let in_flight_now = seek_in_flight;
                let tick = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(guard) = player_bg.lock() else {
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
                                    Some((_, true)) => true, // Final exact settle always runs promptly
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

                        if let Some(p) = pause_req {
                            let _ = guard.set_paused(p);
                        }
                        if let Some((target, exact)) = seek_req {
                            let res = if exact {
                                guard.seek_absolute(target)
                            } else {
                                guard.seek_scrub_fast(target)
                            };
                            if res.is_ok() {
                                next_in_flight = Some(std::time::Instant::now());
                            }
                        }

                        let state = guard.state();
                        let frame = if guard.is_native_metal() {
                            None
                        } else {
                            let (rw, rh) = if is_dragging { (640, 360) } else { (854, 480) };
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

                let Some((mut state, maybe_frame, next_in_flight)) = tick else {
                    continue;
                };
                seek_in_flight = next_in_flight;
                last_paused = state.paused;

                let updated = this.update(cx, |view, cx| {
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
                                    "Trim MPV color state: {mpv_info} | {layer_info}"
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
                    if view.timeline_drag != TimelineDragMode::None || has_pending_seek {
                        state.position = view.state.position;
                    }
                    let changed = maybe_frame.is_some()
                        || (view.state.position - state.position).abs() > 0.02
                        || view.state.paused != state.paused
                        || (view.state.speed - state.speed).abs() > 0.01
                        || view.state.reverse != state.reverse
                        || (view.state.duration - state.duration).abs() > 0.05;
                    view.state = state;
                    let mut peak_changed = false;
                    if let Some(meter) = &view.audio_meter {
                        let ch_n = meter.channel_count();
                        let sample = if !view.state.paused {
                            meter.sample_at(view.state.position).unwrap_or_default()
                        } else {
                            AudioMeterSample::default()
                        };
                        for (ch, slot) in view.peak_hold_db.iter_mut().enumerate().take(ch_n) {
                            let prev = *slot;
                            let next = (prev - 0.6)
                                .max(sample.peak_db(ch))
                                .max(METER_FLOOR_DB);
                            *slot = next;
                            if (prev - next).abs() > 0.05 {
                                peak_changed = true;
                            }
                        }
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

    /// Enters interactive crop editing mode (activating a 16:9 crop if none is currently set).
    pub fn enter_crop_mode(&mut self, cx: &mut Context<Self>) {
        self.crop_editing = true;
        if self.crop.is_none() || self.crop.as_ref().is_some_and(CropRect::is_full_frame) {
            self.select_crop_aspect(CropAspectPreset::Ratio16x9, cx);
        } else {
            cx.notify();
        }
    }

    /// Renders the interactive visual crop overlay box positioned accurately inside the letterboxed viewport.
    fn render_crop_overlay(
        &self,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let crop = self.crop.as_ref()?;
        if crop.is_full_frame() {
            return None;
        }
        let (pic_x, pic_y, pic_w, pic_h) = self.picture_rect_in_viewport(viewport_w, viewport_h);

        let cx0 = pic_x + (crop.x as f32) * pic_w;
        let cy0 = pic_y + (crop.y as f32) * pic_h;
        let cw = (crop.width as f32) * pic_w;
        let ch = (crop.height as f32) * pic_h;

        let dim_label = if let Some((sw, sh)) = self.source_dimensions {
            let pw = (((sw as f64 * crop.width).round() as u32) & !1).max(2);
            let ph = (((sh as f64 * crop.height).round() as u32) & !1).max(2);
            format!("{} · {pw}×{ph}", crop.short_label())
        } else {
            crop.short_label()
        };

        let dim = rgba(0x00000099);
        let editing = self.crop_editing;
        let handle_size = px(11.0);
        let corner_handle = |mode: CropDragMode, cx: &mut Context<Self>| {
            div()
                .w(handle_size)
                .h(handle_size)
                .rounded(px(2.5))
                .bg(rgb(0xf59e0b))
                .border_1()
                .border_color(rgb(0xffffff))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.focus_handle.focus(window, cx);
                        cx.stop_propagation();
                        if let Some(c) = this.crop.clone() {
                            this.crop_drag = Some((mode, ev.position, c));
                        }
                    }),
                )
        };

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
                // Interactive draggable crop frame with rule-of-thirds guides & 4 corner handles
                .child(
                    div()
                        .absolute()
                        .left(px(cx0))
                        .top(px(cy0))
                        .w(px(cw))
                        .h(px(ch))
                        .border_2()
                        .border_color(if editing {
                            rgb(0xf59e0b)
                        } else {
                            rgb(0x38bdf8)
                        })
                        .when(editing, |el| {
                            el.cursor_grab().on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                    this.focus_handle.focus(window, cx);
                                    cx.stop_propagation();
                                    if let Some(c) = this.crop.clone() {
                                        this.crop_drag = Some((CropDragMode::Move, ev.position, c));
                                    }
                                }),
                            )
                        })
                        // Rule-of-thirds guides (shown in crop edit mode)
                        .when(editing, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(relative(1.0 / 3.0))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(1.0))
                                    .bg(rgba(0xffffff38)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(relative(2.0 / 3.0))
                                    .top_0()
                                    .bottom_0()
                                    .w(px(1.0))
                                    .bg(rgba(0xffffff38)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(relative(1.0 / 3.0))
                                    .left_0()
                                    .right_0()
                                    .h(px(1.0))
                                    .bg(rgba(0xffffff38)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(relative(2.0 / 3.0))
                                    .left_0()
                                    .right_0()
                                    .h(px(1.0))
                                    .bg(rgba(0xffffff38)),
                            )
                        })
                        // Live crop pixel readout badge
                        .child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .left(px(4.0))
                                .px_1p5()
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(rgba(0x09090bcc))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if editing { rgb(0xfde68a) } else { rgb(0xbae6fd) })
                                .child(if editing {
                                    dim_label
                                } else {
                                    format!("{dim_label} (C to edit)")
                                }),
                        )
                        // Center crosshair shown while Alt/Option center-scaling
                        .when(editing && self.crop_alt_active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(relative(0.5))
                                    .top(relative(0.5))
                                    .ml(px(-8.0))
                                    .mt(px(-0.5))
                                    .w(px(16.0))
                                    .h(px(1.0))
                                    .bg(rgb(0xfbbf24)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(relative(0.5))
                                    .top(relative(0.5))
                                    .ml(px(-0.5))
                                    .mt(px(-8.0))
                                    .w(px(1.0))
                                    .h(px(16.0))
                                    .bg(rgb(0xfbbf24)),
                            )
                        })
                        // 4 corner + 4 edge resize handles (shown when crop edit mode is active)
                        .when(editing, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(-5.0))
                                    .left(px(-5.0))
                                    .child(corner_handle(CropDragMode::ResizeNW, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-5.0))
                                    .right(px(-5.0))
                                    .child(corner_handle(CropDragMode::ResizeNE, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-5.0))
                                    .left(px(-5.0))
                                    .child(corner_handle(CropDragMode::ResizeSW, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-5.0))
                                    .right(px(-5.0))
                                    .child(corner_handle(CropDragMode::ResizeSE, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-4.0))
                                    .left(relative(0.5))
                                    .ml(px(-14.0))
                                    .w(px(28.0))
                                    .h(px(7.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0xfbbf24))
                                    .border_1()
                                    .border_color(rgb(0x111216))
                                    .cursor_ns_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                            this.focus_handle.focus(window, cx);
                                            cx.stop_propagation();
                                            let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                                            this.crop_drag = Some((CropDragMode::ResizeN, ev.position, c));
                                            cx.notify();
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-4.0))
                                    .left(relative(0.5))
                                    .ml(px(-14.0))
                                    .w(px(28.0))
                                    .h(px(7.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0xfbbf24))
                                    .border_1()
                                    .border_color(rgb(0x111216))
                                    .cursor_ns_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                            this.focus_handle.focus(window, cx);
                                            cx.stop_propagation();
                                            let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                                            this.crop_drag = Some((CropDragMode::ResizeS, ev.position, c));
                                            cx.notify();
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-4.0))
                                    .top(relative(0.5))
                                    .mt(px(-14.0))
                                    .w(px(7.0))
                                    .h(px(28.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0xfbbf24))
                                    .border_1()
                                    .border_color(rgb(0x111216))
                                    .cursor_ew_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                            this.focus_handle.focus(window, cx);
                                            cx.stop_propagation();
                                            let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                                            this.crop_drag = Some((CropDragMode::ResizeW, ev.position, c));
                                            cx.notify();
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .right(px(-4.0))
                                    .top(relative(0.5))
                                    .mt(px(-14.0))
                                    .w(px(7.0))
                                    .h(px(28.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0xfbbf24))
                                    .border_1()
                                    .border_color(rgb(0x111216))
                                    .cursor_ew_resize()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                            this.focus_handle.focus(window, cx);
                                            cx.stop_propagation();
                                            let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                                            this.crop_drag = Some((CropDragMode::ResizeE, ev.position, c));
                                            cx.notify();
                                        }),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

impl Render for MpvPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_mono = cx.theme().mono_font_family.clone();
        let theme_muted = cx.theme().muted_foreground;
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

        let tc = self.timecode_mode.format_position_with_source(
            self.state.position,
            self.source_fps,
            self.source_timecode.as_deref(),
        );
        let dur_str = format_duration(dur);
        let pos_str = format_duration(self.state.position);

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
        let is_freeform_crop = self
            .crop
            .as_ref()
            .is_some_and(|c| !c.is_full_frame() && c.preset.is_none());

        let has_crop = self.crop.as_ref().is_some_and(|c| !c.is_full_frame());
        let show_crop_panel = self.crop_editing || has_crop;
        let meter_channels = if self.show_audio_meter {
            self.audio_meter
                .as_ref()
                .map(|m| m.channel_count())
                .unwrap_or(0)
        } else {
            0
        };
        let viewport_h = if show_crop_panel || self.show_more_controls {
            348.0_f32
        } else {
            408.0_f32
        };
        let viewport_w = (viewport_h * (16.0 / 9.0)).round();
        let recorded_vp = self.viewport_bounds.get();
        let actual_vp_w = f32::from(recorded_vp.size.width);
        let actual_vp_h = f32::from(recorded_vp.size.height);
        let (ov_w, ov_h) = if actual_vp_w > 10.0 && actual_vp_h > 10.0 {
            (actual_vp_w, actual_vp_h)
        } else {
            (viewport_w, viewport_h)
        };
        let crop_overlay = self.render_crop_overlay(ov_w, ov_h, cx);

        let viewport_bounds_paint = self.viewport_bounds.clone();
        let viewport_bounds_drag = self.viewport_bounds.clone();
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
            "Keys: Space · J/K/L · I/O · Shift+L loop · T TC · S shot · ←/→".to_string()
        };

        let has_spectrum = self.audio_spectrum.is_some();
        let show_spectrum = self.show_spectrum && has_spectrum;
        let has_lufs = self.session_lufs.is_some();
        let side_audio_meter: Option<AnyElement> = if !self.show_audio_meter {
            None
        } else if show_spectrum {
            self.audio_spectrum.as_ref().map(|spec| {
                let bands: Vec<f32> = if !self.state.paused {
                    spec.bands_at(self.state.position)
                        .map(|s| s.to_vec())
                        .unwrap_or_else(|| vec![0.0; spec.band_count])
                } else {
                    vec![0.0; spec.band_count]
                };
                div()
                    .h(px(viewport_h))
                    .w(px(88.0))
                    .px_2()
                    .py_2()
                    .rounded(design::radius::LG)
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::well_inset())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(9.0))
                            .font_family(theme_mono.clone())
                            .text_color(theme_muted)
                            .text_center()
                            .child("FFT"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .gap(px(2.0))
                            .children(bands.into_iter().rev().enumerate().map(|(idx, mag)| {
                                let w_frac = mag.clamp(0.03, 1.0);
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
                                    .w_full()
                                    .flex_1()
                                    .rounded(px(1.5))
                                    .bg(design::surface::CANVAS)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(w_frac))
                                            .rounded(px(1.5))
                                            .bg(color),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .id("mpv-viz-to-vu")
                            .h(px(22.0))
                            .rounded(design::radius::XS)
                            .bg(design::surface::CAPSULE)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(design::tooltip("Switch back to vertical VU level meter"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_spectrum = false;
                                cx.notify();
                            }))
                            .child(icon(AmcIcon::MeterBars, 12.0, rgb(0xe4e4e7))),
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
                let vu = render_vertical_audio_meter(
                    sample,
                    meter.channel_count(),
                    &self.peak_hold_db,
                    theme_mono.clone(),
                    theme_muted,
                );
                let lufs_lines = if self.show_session_lufs {
                    self.session_lufs.as_ref().and_then(|tl| {
                        let idx = ((self.state.position.max(0.0) * 10.0).floor() as usize)
                            .min(tl.len().saturating_sub(1));
                        tl.get(idx).map(|snap| {
                            let fmt_v = |v: Option<f64>| {
                                v.map(|x| format!("{x:.1}"))
                                    .unwrap_or_else(|| "-∞".to_string())
                            };
                            (
                                format!("M {}", fmt_v(snap.momentary_lufs)),
                                format!("S {}", fmt_v(snap.short_term_lufs)),
                                format!("I {}", fmt_v(snap.integrated_lufs)),
                            )
                        })
                    })
                } else {
                    None
                };
                div()
                    .h(px(viewport_h))
                    .px_2()
                    .py_2()
                    .rounded(design::radius::LG)
                    .bg(design::surface::WELL)
                    .border(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::well_inset())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(vu)
                    .when_some(lufs_lines, |col, (m_str, s_str, i_str)| {
                        col.child(
                            div()
                                .w_full()
                                .pt_1()
                                .border_t(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(1.0))
                                .text_size(px(9.0))
                                .font_family(theme_mono.clone())
                                .text_color(rgb(0x38bdf8))
                                .child(m_str)
                                .child(s_str)
                                .child(i_str),
                        )
                    })
                    .when(has_spectrum || has_lufs, |col| {
                        col.child(
                            div()
                                .w_full()
                                .pt_1()
                                .border_t(design::HAIRLINE)
                                .border_color(design::ring::SUBTLE)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .when(has_lufs, |row| {
                                    let active = self.show_session_lufs;
                                    row.child(
                                        div()
                                            .id("mpv-viz-lufs")
                                            .h(px(20.0))
                                            .px_1()
                                            .rounded(design::radius::XS)
                                            .bg(if active {
                                                design::chip::SKY.bg
                                            } else {
                                                design::surface::CAPSULE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if active {
                                                design::chip::SKY.border
                                            } else {
                                                design::ring::SUBTLE
                                            })
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(9.0))
                                            .font_family(theme_mono.clone())
                                            .text_color(if active {
                                                Hsla::from(rgb(0x7dd3fc))
                                            } else {
                                                theme_muted
                                            })
                                            .tooltip(design::tooltip(
                                                "Toggle live Momentary / Short-Term / Integrated LUFS",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_session_lufs = !this.show_session_lufs;
                                                cx.notify();
                                            }))
                                            .child("LUFS"),
                                    )
                                })
                                .when(has_spectrum, |row| {
                                    row.child(
                                        div()
                                            .id("mpv-viz-to-fft")
                                            .w(px(22.0))
                                            .h(px(20.0))
                                            .rounded(design::radius::XS)
                                            .bg(design::surface::CAPSULE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(design::tooltip(
                                                "Switch to 24-band FFT frequency spectrum",
                                            ))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_spectrum = true;
                                                cx.notify();
                                            }))
                                            .child(icon(AmcIcon::BarChart, 11.0, rgb(0xa1a1aa))),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            })
        };

        div()
            .size_full()
            .min_h_0()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                    if this.open_track_menu.is_some() {
                        this.open_track_menu = None;
                        cx.notify();
                    }
                }),
            )
            .flex()
            .flex_col()
            .gap_2()
            .child(
                // Centered 16:9 video viewport + right-side vertical multi-channel audio meter
                // (pinned above scrollable controls so native macOS CAMetalLayer never bleeds).
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .justify_center()
                    .gap_3()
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
                            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                                let Some((mode, start_pos, start_crop)) = this.crop_drag.clone() else {
                                    return;
                                };
                                if ev.pressed_button != Some(MouseButton::Left) {
                                    this.finish_crop_drag(cx);
                                    return;
                                }
                                let bounds = viewport_bounds_drag.get();
                                let vp_w = f32::from(bounds.size.width).max(1.0);
                                let vp_h = f32::from(bounds.size.height).max(1.0);
                                let (_, _, pic_w, pic_h) = this.picture_rect_in_viewport(vp_w, vp_h);
                                let dx = (f32::from(ev.position.x - start_pos.x) / pic_w) as f64;
                                let dy = (f32::from(ev.position.y - start_pos.y) / pic_h) as f64;
                                let (sw, sh) = this.source_dimensions.unwrap_or((1920, 1080));
                                let src_aspect = (sw.max(1) as f64) / (sh.max(1) as f64);
                                let updated = apply_crop_drag_with_options(
                                    mode,
                                    &start_crop,
                                    dx,
                                    dy,
                                    src_aspect,
                                    ev.modifiers.shift,
                                    ev.modifiers.alt,
                                );
                                this.crop_alt_active = ev.modifiers.alt && mode != CropDragMode::Move;
                                this.crop = Some(updated);
                                cx.notify();
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.finish_crop_drag(cx);
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.finish_crop_drag(cx);
                                }),
                            )
                            .child({
                                #[cfg(target_os = "macos")]
                                let metal_host_paint = self.native_metal.then(|| self.metal_host.clone()).flatten();
                                #[cfg(target_os = "macos")]
                                let player_paint = self.player.clone();
                                #[cfg(target_os = "macos")]
                                let is_ivf_paint = self
                                    .loaded_file
                                    .as_ref()
                                    .and_then(|p| p.extension())
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("ivf"));
                                #[cfg(target_os = "macos")]
                                let hide_metal = self.loaded_file.is_none()
                                    || self.init_error.is_some()
                                    || self.capturing_screenshot
                                    || self.native_layer_suppressed
                                    || is_ivf_paint;
                                #[cfg(target_os = "macos")]
                                let pending_scrub_paint = self.pending_scrub.clone();
                                #[cfg(target_os = "macos")]
                                let crop_paint = self.crop.clone();
                                #[cfg(target_os = "macos")]
                                let crop_editing_paint = self.crop_editing;
                                #[cfg(target_os = "macos")]
                                let src_dims_paint = self.source_dimensions;
                                #[cfg(target_os = "macos")]
                                let dar_paint = self.display_aspect_ratio;
                                canvas(
                                    move |bounds, window, _| {
                                        viewport_bounds_paint.set(bounds);
                                        #[cfg(target_os = "macos")]
                                        if let Some(host) = &metal_host_paint {
                                            if let Some((dw, dh)) = host.sync_bounds(
                                                bounds,
                                                window.scale_factor(),
                                                hide_metal,
                                            ) {
                                                if let Some(player) = &player_paint
                                                    && let Ok(guard) = player.try_lock()
                                                {
                                                    guard.set_native_surface_size(dw, dh);
                                                } else if let Ok(mut pending) =
                                                    pending_scrub_paint.lock()
                                                {
                                                    pending.surface_size = Some((dw, dh));
                                                }
                                            }
                                            let vp_w = f32::from(bounds.size.width).max(1.0);
                                            let vp_h = f32::from(bounds.size.height).max(1.0);
                                            let aspect = dar_paint
                                                .filter(|a| a.is_finite() && *a > 0.05)
                                                .or_else(|| {
                                                    src_dims_paint.map(|(w, h)| {
                                                        (w.max(1) as f64) / (h.max(1) as f64)
                                                    })
                                                })
                                                .unwrap_or(16.0 / 9.0)
                                                as f32;
                                            let (pic_l, pic_t, pic_w, pic_h) = if vp_w / vp_h > aspect {
                                                let pw = (vp_h * aspect).min(vp_w);
                                                ((vp_w - pw) * 0.5, 0.0, pw, vp_h)
                                            } else {
                                                let ph = (vp_w / aspect).min(vp_h);
                                                (0.0, (vp_h - ph) * 0.5, vp_w, ph)
                                            };
                                            host.sync_crop_overlay(
                                                vp_w,
                                                vp_h,
                                                pic_l,
                                                pic_t,
                                                pic_w,
                                                pic_h,
                                                crop_paint.as_ref(),
                                                crop_editing_paint,
                                                hide_metal,
                                            );
                                        }
                                        #[cfg(not(target_os = "macos"))]
                                        let _ = window;
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0()
                            })
                            .when(self.has_alpha && self.current_frame.is_some(), |el| {
                                el.child(
                                    img(alpha_checkerboard_image())
                                        .absolute()
                                        .inset_0()
                                        .size_full()
                                        .object_fit(ObjectFit::Cover),
                                )
                            })
                            .when_some(self.current_frame.clone(), |el, frame| {
                                el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                            })
                            .when(self.capturing_screenshot, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .bg(rgba(0x09090b99))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .px_3()
                                                .py_1p5()
                                                .rounded(design::radius::MD)
                                                .bg(design::surface::MEDIA_OVERLAY)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::STRONG)
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(0xf5f5f5))
                                                .child("Capturing Still…"),
                                        ),
                                )
                            })
                            .when(
                                self.init_error.is_some()
                                    || self.loaded_file.is_none()
                                    || (!self.native_metal && self.current_frame.is_none())
                                    || self
                                        .loaded_file
                                        .as_ref()
                                        .and_then(|p| p.extension())
                                        .and_then(|e| e.to_str())
                                        .is_some_and(|e| e.eq_ignore_ascii_case("ivf")),
                                |el| {
                                let is_ivf = self
                                    .loaded_file
                                    .as_ref()
                                    .and_then(|p| p.extension())
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("ivf"));
                                if let Some(err) = &self.init_error {
                                    el.child(
                                        div()
                                            .p_4()
                                            .max_w(px(460.0))
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::POPOVER)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DANGER)
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(0xfca5a5))
                                                    .child("Preview Unavailable"),
                                            )
                                            .child(
                                                div()
                                                    .text_center()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(err.clone()),
                                            )
                                            .child(
                                                Button::new("mpv-retry-btn")
                                                    .primary()
                                                    .xsmall()
                                                    .label("Retry")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.retry_mpv_load(cx);
                                                    })),
                                            ),
                                    )
                                } else if is_ivf {
                                    el.child(
                                        div()
                                            .px_5()
                                            .py_3()
                                            .max_w(px(520.0))
                                            .rounded(design::radius::MD)
                                            .bg(design::surface::SUBSURFACE)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .text_center()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Raw AV2 / IVF streams cannot be decoded by libmpv directly. Use Metadata or Export to Matroska (.mkv) to inspect."),
                                    )
                                } else {
                                    let msg = if self.loaded_file.is_some() {
                                        "Decoding preview frame..."
                                    } else {
                                        "Click Preview on any queued clip to load libmpv"
                                    };
                                    el.child(
                                        div()
                                            .w_full()
                                            .max_w(px(620.0))
                                            .px_6()
                                            .text_center()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child(msg),
                                    )
                                }
                            })
                            .when_some(crop_overlay, |el, overlay| el.child(overlay))
                            .when(!self.native_metal, |el| {
                                el.when_some(speed_badge.clone(), |el, badge| {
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
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(self.tc_jump_active, |row| {
                                            let buf = if self.tc_jump_buffer.is_empty() {
                                                "Type TC / +10 / f120 (Enter)".to_string()
                                            } else {
                                                format!("Jump: {}", self.tc_jump_buffer)
                                            };
                                            row.child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded(design::radius::XS)
                                                    .bg(design::chip::BLUE.bg)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SELECTED)
                                                    .text_xs()
                                                    .font_family(theme_mono.clone())
                                                    .text_color(rgb(0xdbeafe))
                                                    .child(buf),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id("mpv-tc-jump-btn")
                                                .px_1p5()
                                                .py(px(2.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::MEDIA_OVERLAY)
                                                .border(design::HAIRLINE)
                                                .border_color(if self.tc_jump_active {
                                                    design::ring::SELECTED
                                                } else {
                                                    design::ring::DEFAULT
                                                })
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.focus_handle.focus(window, cx);
                                                    this.tc_jump_active = !this.tc_jump_active;
                                                    this.tc_jump_buffer.clear();
                                                    cx.notify();
                                                }))
                                                .tooltip(design::tooltip(
                                                    "Jump to timecode (G) — e.g. +10, -1:00, f120, 01:00:05:00",
                                                ))
                                                .child("Go"),
                                        )
                                        .child(
                                            div()
                                                .id("mpv-timecode-badge")
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::surface::MEDIA_OVERLAY)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::DEFAULT)
                                                .hover(|s| s.border_color(design::ring::STRONG))
                                                .cursor_pointer()
                                                .text_xs()
                                                .font_family(theme_mono.clone())
                                                .text_color(rgb(0xf5f5f5))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.timecode_mode = this.timecode_mode.next();
                                                    cx.notify();
                                                }))
                                                .tooltip(design::tooltip(
                                                    "Click or press T to cycle SMPTE / Source TC / Elapsed / Frames",
                                                ))
                                                .child(tc.clone()),
                                        ),
                                )
                            }),
                    )
                    .when_some(side_audio_meter, |row, meter| row.child(meter)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("mpv-preview-controls-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_2()
                            // Clean Studio HUD & Track Switcher strip directly below video
                            .child({
                        let audio_pill_label = if self.selected_audio_track == Some(0) {
                            "Audio: Off ▾".to_string()
                        } else if self.audio_track_count > 1 {
                            let cur_idx = self
                                .selected_audio_track
                                .and_then(|n| n.checked_sub(1))
                                .unwrap_or(0);
                            let ch_tag = self
                                .audio_track_channels
                                .get(cur_idx)
                                .copied()
                                .map(|ch| match ch {
                                    1 => "Mono".to_string(),
                                    2 => "Stereo".to_string(),
                                    6 => "5.1".to_string(),
                                    8 => "7.1".to_string(),
                                    n => format!("{n}ch"),
                                })
                                .unwrap_or_default();
                            if ch_tag.is_empty() {
                                format!("Track {}/{} ▾", cur_idx + 1, self.audio_track_count)
                            } else {
                                format!(
                                    "Track {}/{} · {ch_tag} ▾",
                                    cur_idx + 1,
                                    self.audio_track_count
                                )
                            }
                        } else {
                            let ch_tag = self
                                .audio_track_channels
                                .first()
                                .copied()
                                .map(|ch| match ch {
                                    1 => "Mono".to_string(),
                                    2 => "Stereo".to_string(),
                                    6 => "5.1 (6ch)".to_string(),
                                    8 => "7.1 (8ch)".to_string(),
                                    n => format!("{n}ch"),
                                })
                                .unwrap_or_else(|| "Audio".to_string());
                            format!("{ch_tag} ▾")
                        };
                        let aud_menu_open = self.open_track_menu == Some(PreviewTrackMenu::Audio);
                        let sub_menu_open = self.open_track_menu == Some(PreviewTrackMenu::Subtitle);
                        let sub_pill_label = match self.selected_subtitle_track {
                            None => format!("Sub: Off/{} ▾", self.subtitle_track_count),
                            Some(n) => format!("Sub {n}/{} ▾", self.subtitle_track_count),
                        };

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
                                    .gap_1p5()
                                    .when_some(speed_badge, |row, badge| {
                                        row.child(
                                            div()
                                                .px_2()
                                                .py(px(1.5))
                                                .rounded(px(4.0))
                                                .bg(rgba(0xf59e0bcc))
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0x111216))
                                                .child(badge),
                                        )
                                    })
                                    .when(self.audio_track_count >= 1, |row| {
                                        let btn = Button::new("mpv-audio-track")
                                            .xsmall()
                                            .label(audio_pill_label)
                                            .tooltip(
                                                "Switch preview audio track (updates waveform & channel meter)",
                                            );
                                        let btn = if aud_menu_open {
                                            btn.primary()
                                        } else if self.audio_track_count > 1 {
                                            btn.outline()
                                        } else {
                                            btn.ghost()
                                        };
                                        row.child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .child(btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_track_menu = if this.open_track_menu
                                                        == Some(PreviewTrackMenu::Audio)
                                                    {
                                                        None
                                                    } else {
                                                        Some(PreviewTrackMenu::Audio)
                                                    };
                                                    cx.notify();
                                                }))),
                                        )
                                    })
                                    .when(self.subtitle_track_count > 0, |row| {
                                        let btn = Button::new("mpv-sub-track")
                                            .xsmall()
                                            .label(sub_pill_label);
                                        let btn = if sub_menu_open {
                                            btn.primary()
                                        } else {
                                            btn.ghost()
                                        };
                                        row.child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .child(btn.on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_track_menu = if this.open_track_menu
                                                        == Some(PreviewTrackMenu::Subtitle)
                                                    {
                                                        None
                                                    } else {
                                                        Some(PreviewTrackMenu::Subtitle)
                                                    };
                                                    cx.notify();
                                                }))),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .when(self.tc_jump_active, |row| {
                                        let buf = if self.tc_jump_buffer.is_empty() {
                                            "Type TC / +10 / f120 (Enter)".to_string()
                                        } else {
                                            format!("Jump: {}", self.tc_jump_buffer)
                                        };
                                        row.child(
                                            div()
                                                .px_2()
                                                .py(px(2.0))
                                                .rounded(design::radius::XS)
                                                .bg(design::chip::BLUE.bg)
                                                .border(design::HAIRLINE)
                                                .border_color(design::ring::SELECTED)
                                                .text_xs()
                                                .font_family(theme_mono.clone())
                                                .text_color(rgb(0xdbeafe))
                                                .child(buf),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(theme_mono.clone())
                                            .text_color(theme_muted)
                                            .child(format!("{pos_str} / {dur_str}")),
                                    )
                                    .child(
                                        div()
                                            .id("mpv-tc-jump-btn")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(design::radius::SM)
                                            .bg(if self.tc_jump_active {
                                                design::chip::BLUE.bg
                                            } else {
                                                design::surface::CAPSULE
                                            })
                                            .border(design::HAIRLINE)
                                            .border_color(if self.tc_jump_active {
                                                design::ring::SELECTED
                                            } else {
                                                design::ring::DEFAULT
                                            })
                                            .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.focus_handle.focus(window, cx);
                                                this.tc_jump_active = !this.tc_jump_active;
                                                this.tc_jump_buffer.clear();
                                                cx.notify();
                                            }))
                                            .tooltip(design::tooltip(
                                                "Jump to timecode (G) — e.g. +10, -1:00, f120, 01:00:05:00",
                                            ))
                                            .child(icon(
                                                AmcIcon::Clock,
                                                13.0,
                                                if self.tc_jump_active {
                                                    rgb(0x93c5fd)
                                                } else {
                                                    rgb(0xb4b4be)
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id("mpv-timecode-badge")
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(design::radius::XS)
                                            .bg(design::surface::MEDIA_OVERLAY)
                                            .border(design::HAIRLINE)
                                            .border_color(design::ring::DEFAULT)
                                            .hover(|s| s.border_color(design::ring::STRONG))
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_family(theme_mono.clone())
                                            .text_color(rgb(0xf5f5f5))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.timecode_mode = this.timecode_mode.next();
                                                cx.notify();
                                            }))
                                            .tooltip(design::tooltip(
                                                "Click or press T to cycle SMPTE / Source TC / Frames",
                                            ))
                                            .child(tc),
                                    ),
                            )
                    })
            // Interactive Filmstrip + Multi-Channel Waveform Trim Timeline
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(if self.compact_timeline {
                        24.0
                    } else if meter_channels > 4 {
                        62.0
                    } else {
                        52.0
                    }))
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
                                let bounds = bounds_cell.get();
                                let w = f32::from(bounds.size.width).max(1.0);
                                let rel_x = (f32::from(ev.position.x) - f32::from(bounds.origin.x))
                                    .clamp(0.0, w);
                                let frac = (rel_x / w) as f64;
                                let dur = this.state.duration.max(0.0);
                                let anchor = frac * dur;
                                if dur > 0.0 && (ev.modifiers.control || ev.modifiers.platform) {
                                    this.begin_timeline_drag(TimelineDragMode::PaintRange {
                                        anchor_secs: anchor,
                                    });
                                } else if dur > 0.0
                                    && ev.modifiers.shift
                                    && (this.trim.start.is_some() || this.trim.end.is_some())
                                {
                                    let orig_start = this.trim.start.unwrap_or(0.0);
                                    let orig_end = this.trim.end.unwrap_or(dur);
                                    if anchor >= orig_start && anchor <= orig_end {
                                        this.begin_timeline_drag(TimelineDragMode::SlideWindow {
                                            anchor_secs: anchor,
                                            orig_start,
                                            orig_end,
                                        });
                                    } else {
                                        this.begin_timeline_drag(TimelineDragMode::Scrub);
                                    }
                                } else {
                                    this.begin_timeline_drag(TimelineDragMode::Scrub);
                                }
                                this.update_timeline_drag(frac, cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if this.gain_dragging {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                this.gain_dragging = false;
                                this.reextract_waveform(cx);
                                cx.notify();
                                return;
                            }
                            let bounds = timeline_bounds_click.get();
                            let h = f32::from(bounds.size.height).max(1.0);
                            let rel_y =
                                (f32::from(ev.position.y) - f32::from(bounds.origin.y)).clamp(0.0, h);
                            let frac = (rel_y / h) as f64;
                            // Inverse of top_frac = 0.90 - norm * 0.80, snapped to 0.5 dB steps
                            let norm = ((0.90 - frac) / 0.80).clamp(0.0, 1.0);
                            let raw_db = -24.0 + norm * 36.0;
                            let snapped = (raw_db * 2.0).round() / 2.0;
                            if (snapped - this.export_gain_db).abs() > 0.01 {
                                this.export_gain_db = snapped.clamp(-24.0, 12.0);
                                this.sync_mpv_export_gain();
                                if let Some(id) = this.active_item_id {
                                    cx.emit(MpvPreviewEvent::ExportGainChanged {
                                        item_id: id,
                                        gain_db: this.export_gain_db,
                                    });
                                }
                                cx.notify();
                            }
                            return;
                        }
                        if this.timeline_drag == TimelineDragMode::None {
                            return;
                        }
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.finish_timeline_drag(cx);
                            return;
                        }
                        let bounds = timeline_bounds_click.get();
                        let w = f32::from(bounds.size.width).max(1.0);
                        let rel_x =
                            (f32::from(ev.position.x) - f32::from(bounds.origin.x)).clamp(0.0, w);
                        let frac = (rel_x / w) as f64;
                        this.update_timeline_drag(frac, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.gain_dragging {
                                this.gain_dragging = false;
                                this.reextract_waveform(cx);
                                cx.notify();
                            }
                            this.finish_timeline_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.gain_dragging {
                                this.gain_dragging = false;
                                this.reextract_waveform(cx);
                                cx.notify();
                            }
                            this.finish_timeline_drag(cx);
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
                                // Interactive Horizontal Export Volume Gain overlay line (drag vertically in 0.5 dB steps; double-click resets to 0 dB)
                                .when(self.apply_gain_to_export && !self.loudness_active, |w| {
                                    // Map -24..+12 dB to top fraction 0.90..0.10 (0 dB ~ 0.37)
                                    let norm = ((self.export_gain_db + 24.0) / 36.0).clamp(0.0, 1.0);
                                    let top_frac = (0.90 - norm * 0.80) as f32;
                                    let clipping = self.export_gain_db > 0.05;
                                    w.child(
                                        div()
                                            .id("mpv-gain-line-drag")
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .top(relative((top_frac - 0.06).max(0.0)))
                                            .h(px(12.0))
                                            .cursor_ns_resize()
                                            .flex()
                                            .items_center()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                    cx.stop_propagation();
                                                    if ev.click_count >= 2 {
                                                        this.export_gain_db = 0.0;
                                                        this.sync_mpv_export_gain();
                                                        this.reextract_waveform(cx);
                                                        if let Some(id) = this.active_item_id {
                                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                                item_id: id,
                                                                gain_db: 0.0,
                                                            });
                                                        }
                                                    } else {
                                                        this.gain_dragging = true;
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .h(px(2.0))
                                                    .bg(if clipping {
                                                        rgba(0xfbbf24ee)
                                                    } else {
                                                        rgba(0x38bdf8ee)
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .right_2()
                                            .top(relative((top_frac - 0.14).max(0.02)))
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .bg(if clipping {
                                                rgba(0xf59e0bdd)
                                            } else {
                                                rgba(0x0284c7dd)
                                            })
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(if clipping {
                                                rgb(0x111216)
                                            } else {
                                                rgb(0xffffff)
                                            })
                                            .child(if clipping {
                                                format!("{:+.1} dB ⚠", self.export_gain_db)
                                            } else {
                                                format!("{:+.1} dB", self.export_gain_db)
                                            }),
                                    )
                                })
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
                                .border_t_2()
                                .border_b_2()
                                .border_color(rgb(0xf59e0b)),
                        )
                    })
                    // Draggable Left Trim-In Handle
                    .when(dur > 0.0, |el| {
                        let active_in = self.timeline_drag == TimelineDragMode::TrimIn
                            || self.trim.start.is_some();
                        el.child(
                            div()
                                .id("mpv-trim-in-handle")
                                .absolute()
                                .left(relative(in_frac.min(0.97)))
                                .top_0()
                                .bottom_0()
                                .w(px(10.0))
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
                                        let dur = this.state.duration.max(0.0);
                                        if ev.modifiers.alt && dur > 0.0 {
                                            let s = this.trim.start.unwrap_or(0.0);
                                            let e = this.trim.end.unwrap_or(dur);
                                            this.begin_timeline_drag(
                                                TimelineDragMode::SymmetricTrim {
                                                    center_secs: (s + e) * 0.5,
                                                },
                                            );
                                        } else {
                                            this.begin_timeline_drag(TimelineDragMode::TrimIn);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(16.0))
                                        .rounded(px(1.0))
                                        .bg(rgb(0x111216)),
                                ),
                        )
                    })
                    // Draggable Right Trim-Out Handle
                    .when(dur > 0.0, |el| {
                        let active_out = self.timeline_drag == TimelineDragMode::TrimOut
                            || self.trim.end.is_some();
                        let right_offset = (1.0 - out_frac).clamp(0.0, 0.97);
                        el.child(
                            div()
                                .id("mpv-trim-out-handle")
                                .absolute()
                                .right(relative(right_offset))
                                .top_0()
                                .bottom_0()
                                .w(px(10.0))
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
                                        let dur = this.state.duration.max(0.0);
                                        if ev.modifiers.alt && dur > 0.0 {
                                            let s = this.trim.start.unwrap_or(0.0);
                                            let e = this.trim.end.unwrap_or(dur);
                                            this.begin_timeline_drag(
                                                TimelineDragMode::SymmetricTrim {
                                                    center_secs: (s + e) * 0.5,
                                                },
                                            );
                                        } else {
                                            this.begin_timeline_drag(TimelineDragMode::TrimOut);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(16.0))
                                        .rounded(px(1.0))
                                        .bg(rgb(0x111216)),
                                ),
                        )
                    })
                    // Chapter marker ticks along top edge (clickable to jump to chapter start)
                    .when(self.show_chapters && !self.chapters.is_empty() && dur > 0.0, |el| {
                        let markers: Vec<(usize, f32, f64, String)> = self
                            .chapters
                            .iter()
                            .enumerate()
                            .map(|(idx, ch)| {
                                let frac = (ch.start_time / dur).clamp(0.0, 0.992) as f32;
                                let title = ch
                                    .title
                                    .clone()
                                    .unwrap_or_else(|| format!("Chapter {}", idx + 1));
                                (idx, frac, ch.start_time, title)
                            })
                            .collect();
                        el.children(markers.into_iter().map(|(idx, frac, start_s, title)| {
                            div()
                                .id(SharedString::from(format!("mpv-chap-{idx}")))
                                .absolute()
                                .left(relative(frac))
                                .top_0()
                                .w(px(6.0))
                                .h(px(12.0))
                                .rounded_b(px(2.0))
                                .bg(rgb(0xfacc15))
                                .border(design::HAIRLINE)
                                .border_color(rgb(0x111216))
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.seek_absolute(start_s, cx);
                                }))
                                .tooltip(design::tooltip(format!(
                                    "{title} · {}",
                                    format_duration(start_s)
                                )))
                        }))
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
            // Clean Icon-Only Studio Primary Controls Bar (Transport + Trim + Tools)
            .child({
                let icon_btn = |id: &'static str, active: bool, tip: &'static str| {
                    div()
                        .id(id)
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(design::radius::MD)
                        .bg(if active {
                            design::chip::SKY.bg
                        } else {
                            design::surface::CAPSULE
                        })
                        .border(design::HAIRLINE)
                        .border_color(if active {
                            design::chip::SKY.border
                        } else {
                            design::ring::DEFAULT
                        })
                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .tooltip(design::tooltip(tip))
                };
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    // Left: Transport & Trim icon buttons + compact trim summary
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child(
                                icon_btn("mpv-back-1f", false, "Step back 1 frame (←)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_frame(false, cx);
                                    }))
                                    .child(icon(AmcIcon::StepBack, 14.0, rgb(0xd4d4d8))),
                            )
                            .child(
                                div()
                                    .id("mpv-play-pause")
                                    .w(px(32.0))
                                    .h(px(28.0))
                                    .rounded(design::radius::MD)
                                    .bg(rgb(0x2563eb))
                                    .hover(|s| s.bg(rgb(0x3b82f6)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(design::tooltip(if self.state.paused {
                                        "Play (Space)"
                                    } else {
                                        "Pause (Space)"
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_pause(cx);
                                    }))
                                    .child(icon(
                                        if self.state.paused {
                                            AmcIcon::PlaySolid
                                        } else {
                                            AmcIcon::PauseSolid
                                        },
                                        14.0,
                                        rgb(0xffffff),
                                    )),
                            )
                            .child(
                                icon_btn("mpv-fwd-1f", false, "Step forward 1 frame (→)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_frame(true, cx);
                                    }))
                                    .child(icon(AmcIcon::StepForward, 14.0, rgb(0xd4d4d8))),
                            )
                            .child(
                                div()
                                    .mx_1()
                                    .h(px(16.0))
                                    .w(px(1.0))
                                    .bg(design::ring::DEFAULT),
                            )
                            .child(
                                icon_btn("trim-set-in", self.trim.start.is_some(), "Set Trim In (I)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_trim_in(cx);
                                    }))
                                    .child(icon(
                                        AmcIcon::TrimIn,
                                        14.0,
                                        if self.trim.start.is_some() {
                                            rgb(0xfbbf24)
                                        } else {
                                            rgb(0xd4d4d8)
                                        },
                                    )),
                            )
                            .child(
                                icon_btn("trim-set-out", self.trim.end.is_some(), "Set Trim Out (O)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_trim_out(cx);
                                    }))
                                    .child(icon(
                                        AmcIcon::TrimOut,
                                        14.0,
                                        if self.trim.end.is_some() {
                                            rgb(0xfbbf24)
                                        } else {
                                            rgb(0xd4d4d8)
                                        },
                                    )),
                            )
                            .when(has_trim, |el| {
                                el.child(
                                    icon_btn(
                                        "trim-clear",
                                        false,
                                        "Clear trim points (Alt+X / Shift+X)",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_trim(cx);
                                    }))
                                    .child(icon(AmcIcon::Close, 13.0, rgb(0xa1a1aa))),
                                )
                                .child(
                                    div()
                                        .ml_1()
                                        .text_xs()
                                        .font_family(theme_mono.clone())
                                        .text_color(rgb(0xfbbf24))
                                        .child(trim_summary.clone()),
                                )
                            }),
                    )
                    // Right: Clean icon-only studio tool buttons
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("mpv-crop-toggle")
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(design::radius::MD)
                                    .bg(if self.crop_editing {
                                        design::chip::AMBER.bg
                                    } else if has_crop {
                                        design::chip::SKY.bg
                                    } else {
                                        design::surface::CAPSULE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if self.crop_editing {
                                        design::chip::AMBER.border
                                    } else if has_crop {
                                        design::chip::SKY.border
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(design::tooltip(
                                        "Crop tool (C · R to reset · ⌘1–7 aspect ratios)",
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.crop_editing {
                                            this.crop_editing = false;
                                        } else {
                                            this.enter_crop_mode(cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        AmcIcon::Crop,
                                        14.0,
                                        if self.crop_editing {
                                            rgb(0xfbbf24)
                                        } else if has_crop {
                                            rgb(0x38bdf8)
                                        } else {
                                            rgb(0xd4d4d8)
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("mpv-mute")
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(design::radius::MD)
                                    .bg(if self.muted {
                                        rgba(0xef444424)
                                    } else {
                                        design::surface::CAPSULE
                                    })
                                    .border(design::HAIRLINE)
                                    .border_color(if self.muted {
                                        rgba(0xef444466)
                                    } else {
                                        design::ring::DEFAULT
                                    })
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(design::tooltip(if self.muted {
                                        "Unmute preview audio (M)"
                                    } else {
                                        "Mute preview audio (M)"
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_mute(cx);
                                    }))
                                    .child(icon(
                                        if self.muted {
                                            AmcIcon::VolumeOff
                                        } else {
                                            AmcIcon::VolumeOn
                                        },
                                        14.0,
                                        if self.muted {
                                            rgb(0xf87171)
                                        } else {
                                            rgb(0xd4d4d8)
                                        },
                                    )),
                            )
                            .child(
                                icon_btn(
                                    "mpv-loop-toggle",
                                    self.loop_enabled,
                                    "Loop trim range (Shift+L)",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_loop(cx);
                                }))
                                .child(icon(
                                    AmcIcon::Repeat,
                                    14.0,
                                    if self.loop_enabled {
                                        rgb(0x38bdf8)
                                    } else {
                                        rgb(0xa1a1aa)
                                    },
                                )),
                            )
                            .when(self.audio_meter.is_some(), |el| {
                                el.child(
                                    icon_btn(
                                        "mpv-meter-toggle",
                                        self.show_audio_meter,
                                        "Show / hide audio level meter (⌘A)",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_audio_meter = !this.show_audio_meter;
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        AmcIcon::MeterBars,
                                        14.0,
                                        if self.show_audio_meter {
                                            rgb(0x38bdf8)
                                        } else {
                                            rgb(0xa1a1aa)
                                        },
                                    )),
                                )
                            })
                            .when_some(self.active_item_id, |el, id| {
                                el.child(
                                    icon_btn(
                                        "mpv-snapshot",
                                        self.capturing_screenshot,
                                        "Capture full-resolution still frame (S)",
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let ts = this.state.position.max(0.0);
                                        this.capturing_screenshot = true;
                                        cx.emit(MpvPreviewEvent::TakeScreenshot {
                                            item_id: id,
                                            timestamp_secs: ts,
                                        });
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        AmcIcon::Camera,
                                        14.0,
                                        if self.capturing_screenshot {
                                            rgb(0xfbbf24)
                                        } else {
                                            rgb(0xd4d4d8)
                                        },
                                    )),
                                )
                                .when_some(self.last_screenshot_path.clone(), |row, still_path| {
                                    let drag_path = still_path.clone();
                                    row.child(
                                        icon_btn(
                                            "mpv-reveal-still",
                                            false,
                                            "Reveal last captured still frame in file manager",
                                        )
                                        .on_click(move |_, _, _| {
                                            crate::reveal_path_on_disk(&still_path);
                                        })
                                        .child(icon(AmcIcon::Folder, 14.0, rgb(0xd4d4d8))),
                                    )
                                    .child(render_draggable_file_chip(
                                        "mpv-drag-still",
                                        drag_path,
                                        "Still".to_string(),
                                        None,
                                    ))
                                })
                                .child(
                                    icon_btn(
                                        "mpv-fullscreen",
                                        false,
                                        "Open Fullscreen Player (F)",
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(MpvPreviewEvent::OpenFullscreen { item_id: id });
                                    }))
                                    .child(icon(AmcIcon::Maximize, 14.0, rgb(0xd4d4d8))),
                                )
                            })
                            .child(
                                icon_btn(
                                    "mpv-more-tools",
                                    self.show_more_controls,
                                    "More tools: keyframes, waveform display, gain, volume & chapters",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_more_controls = !this.show_more_controls;
                                    cx.notify();
                                }))
                                .child(icon(
                                    AmcIcon::MoreHorizontal,
                                    14.0,
                                    if self.show_more_controls {
                                        rgb(0x38bdf8)
                                    } else {
                                        rgb(0xa1a1aa)
                                    },
                                )),
                            ),
                    )
            })
            // Clean Dedicated Crop Tool Panel (visible whenever Crop tool is active or crop is set)
            .when(show_crop_panel, |el| {
                el.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_2()
                        .rounded(design::radius::MD)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(if self.crop_editing {
                            design::chip::AMBER.border
                        } else {
                            design::ring::DEFAULT
                        })
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if self.crop_editing {
                                                    rgb(0xfde68a)
                                                } else {
                                                    rgb(0x7dd3fc)
                                                })
                                                .mr_1()
                                                .child("Crop:"),
                                        )
                                        .child({
                                            let btn = Button::new("crop-freeform")
                                                .xsmall()
                                                .label("Free");
                                            let btn = if is_freeform_crop
                                                || (self.crop_editing && active_crop_preset.is_none())
                                            {
                                                btn.primary()
                                            } else {
                                                btn.ghost()
                                            };
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.activate_freeform_crop(cx);
                                            }))
                                        })
                                        .children(CropAspectPreset::ALL.iter().copied().map(
                                            |aspect| {
                                                let active = active_crop_preset == Some(aspect);
                                                let btn = Button::new(SharedString::from(format!(
                                                    "crop-{:?}",
                                                    aspect
                                                )))
                                                .xsmall()
                                                .label(aspect.label());
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.select_crop_aspect(aspect, cx);
                                                }))
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(has_crop, |row| {
                                            row.child(
                                                Button::new("crop-center")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Center")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.center_crop(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("crop-reset-btn")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Reset")
                                                    .tooltip("Reset crop to full frame (R)")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.crop = None;
                                                        this.crop_editing = false;
                                                        if let Some(item_id) = this.active_item_id {
                                                            cx.emit(MpvPreviewEvent::CropChanged {
                                                                item_id,
                                                                crop: None,
                                                            });
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                        })
                                        .when(self.crop_editing, |row| {
                                            row.child(
                                                Button::new("crop-done-btn")
                                                    .primary()
                                                    .xsmall()
                                                    .label("Done")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.crop_editing = false;
                                                        cx.notify();
                                                    })),
                                            )
                                        }),
                                ),
                        )
                        .when(has_crop, |box_el| {
                            box_el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .when_some(
                                        self.crop.as_ref().and_then(|c| {
                                            self.source_dimensions.map(|d| (c.clone(), d))
                                        }),
                                        |row, (c, (sw, sh))| {
                                            let px_x = (c.x * sw as f64).round() as i32;
                                            let px_y = (c.y * sh as f64).round() as i32;
                                            let px_w = (c.width * sw as f64).round() as i32;
                                            let px_h = (c.height * sh as f64).round() as i32;
                                            let anamorphic =
                                                self.display_aspect_ratio.is_some_and(|dar| {
                                                    let sar = (sw.max(1) as f64) / (sh.max(1) as f64);
                                                    (dar - sar).abs() > 0.03
                                                });
                                            let dims_label = if anamorphic {
                                                format!("X:{px_x} Y:{px_y} · {px_w}×{px_h} (sq px)")
                                            } else {
                                                format!("X:{px_x} Y:{px_y} · {px_w}×{px_h}")
                                            };
                                            row.child(
                                                div()
                                                    .px_2()
                                                    .py(px(1.0))
                                                    .rounded(design::radius::XS)
                                                    .bg(design::surface::WELL)
                                                    .border(design::HAIRLINE)
                                                    .border_color(design::ring::SUBTLE)
                                                    .text_xs()
                                                    .font_family(theme_mono.clone())
                                                    .text_color(rgb(0xfde68a))
                                                    .child(dims_label),
                                            )
                                            .child(
                                                Button::new("crop-x-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("X−")
                                                    .tooltip("Nudge X −16px (Shift+Click: −2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(-step, 0, 0, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-x-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("X+")
                                                    .tooltip("Nudge X +16px (Shift+Click: +2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(step, 0, 0, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-y-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Y−")
                                                    .tooltip("Nudge Y −16px (Shift+Click: −2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, -step, 0, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-y-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("Y+")
                                                    .tooltip("Nudge Y +16px (Shift+Click: +2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, step, 0, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-w-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("W−")
                                                    .tooltip("Shrink width −16px (Shift+Click: −2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, 0, -step, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-w-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("W+")
                                                    .tooltip("Expand width +16px (Shift+Click: +2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, 0, step, 0, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-h-dec")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("H−")
                                                    .tooltip("Shrink height −16px (Shift+Click: −2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, 0, 0, -step, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("crop-h-inc")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("H+")
                                                    .tooltip("Expand height +16px (Shift+Click: +2px)")
                                                    .on_click(cx.listener(
                                                        |this, ev: &ClickEvent, _, cx| {
                                                            let step =
                                                                if ev.modifiers().shift { 2 } else { 16 };
                                                            this.adjust_crop_pixels(0, 0, 0, step, cx);
                                                        },
                                                    )),
                                            )
                                        },
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .ml_1()
                                            .child("Drag corners/edges on video · Shift locks ratio · Alt scales from center"),
                                    ),
                            )
                        })
                        .when(self.is_stream_copy && has_crop, |box_el| {
                            box_el.child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(design::radius::XS)
                                    .bg(rgba(0xf59e0b22))
                                    .border(design::HAIRLINE)
                                    .border_color(rgba(0xf59e0b88))
                                    .text_xs()
                                    .text_color(rgb(0xfcd34d))
                                    .child("⚠ Crop requires re-encoding (ignored in Stream Copy preset)"),
                            )
                        }),
                )
            })
            // Collapsible Pro / Secondary Controls Drawer (keeps main bar clean like SwiftUI)
            .when(self.show_more_controls, |el| {
                let kf_suffix = if let Some(gop) = self.keyframes.average_gop_seconds() {
                    format!("{} KF ({gop:.1}s GOP)", self.keyframes.len())
                } else if !self.keyframes.is_empty() {
                    format!("{} KF", self.keyframes.len())
                } else {
                    String::new()
                };
                el.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_1p5()
                        .rounded(design::radius::SM)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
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
                            Button::new("mpv-l")
                                .ghost()
                                .xsmall()
                                .label("▶▶ L")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.shuttle_jkl(1, cx);
                                })),
                        )
                        .child(
                            Button::new("mpv-vol-dn")
                                .ghost()
                                .xsmall()
                                .label("Vol −")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.adjust_volume(-10.0, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(theme_mono.clone())
                                .text_color(theme_muted)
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
                                .label("Vol +")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.adjust_volume(10.0, cx);
                                })),
                        )
                        .when(has_trim, |row| {
                            row.child(
                                Button::new("trim-jump-in")
                                    .ghost()
                                    .xsmall()
                                    .label("→In")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.seek_absolute(this.trim.start.unwrap_or(0.0), cx);
                                    })),
                            )
                            .child(
                                Button::new("trim-jump-out")
                                    .ghost()
                                    .xsmall()
                                    .label("→Out")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let end = this.trim.end.unwrap_or(this.state.duration);
                                        this.seek_absolute(end, cx);
                                    })),
                            )
                        })
                        .when(!self.keyframes.is_empty(), |row| {
                            row.child(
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
                            .when(!kf_suffix.is_empty(), |b| {
                                b.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_muted)
                                        .child(kf_suffix),
                                )
                            })
                        })
                        .when(!self.chapters.is_empty(), |row| {
                            let btn = Button::new("mpv-chapters-toggle")
                                .xsmall()
                                .label(format!("Ch ({})", self.chapters.len()));
                            let btn = if self.show_chapters {
                                btn.primary()
                            } else {
                                btn.ghost()
                            };
                            row.child(btn.on_click(cx.listener(|this, _, _, cx| {
                                this.show_chapters = !this.show_chapters;
                                cx.notify();
                            })))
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
                        .child({
                            let b = Button::new("mpv-timeline-compact")
                                .xsmall()
                                .label(if self.compact_timeline { "Full Bar" } else { "Compact" })
                                .tooltip("Toggle compact timeline height");
                            let b = if self.compact_timeline { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                this.compact_timeline = !this.compact_timeline;
                                cx.notify();
                            }))
                        })
                        .child({
                            let b = Button::new("mpv-wave-log-scale")
                                .xsmall()
                                .label(if self.waveform_log_scale { "Log dB" } else { "Lin" })
                                .tooltip("Toggle logarithmic dB vs linear waveform scale");
                            let b = if self.waveform_log_scale {
                                b.primary()
                            } else {
                                b.ghost()
                            };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                let next = !this.waveform_log_scale;
                                this.waveform_log_scale = next;
                                this.reextract_waveform(cx);
                                cx.emit(MpvPreviewEvent::WaveformLogScaleChanged(next));
                                cx.notify();
                            }))
                        })
                        .child({
                            let gain_on = self.apply_gain_to_export && !self.loudness_active;
                            let b = Button::new("mpv-export-gain-toggle")
                                .xsmall()
                                .disabled(self.loudness_active)
                                .label(if gain_on {
                                    format!("Gain {:+.1}dB", self.export_gain_db)
                                } else {
                                    "Gain".to_string()
                                })
                                .tooltip(if self.loudness_active {
                                    "Disabled while Loudness Normalization is active"
                                } else {
                                    "Apply audio gain line to export & live preview"
                                });
                            let b = if gain_on { b.primary() } else { b.ghost() };
                            b.on_click(cx.listener(|this, _, _, cx| {
                                if this.loudness_active {
                                    return;
                                }
                                this.apply_gain_to_export = !this.apply_gain_to_export;
                                let emitted = if this.apply_gain_to_export {
                                    this.export_gain_db
                                } else {
                                    0.0
                                };
                                this.sync_mpv_export_gain();
                                this.reextract_waveform(cx);
                                if let Some(id) = this.active_item_id {
                                    cx.emit(MpvPreviewEvent::ExportGainChanged {
                                        item_id: id,
                                        gain_db: emitted,
                                    });
                                }
                                cx.notify();
                            }))
                        })
                        .when(!(self.apply_gain_to_export && !self.loudness_active), |row| {
                            let z = self.waveform_display_zoom;
                            let btn = Button::new("mpv-wave-zoom")
                                .xsmall()
                                .label(format!("Wave {z:.0}×"))
                                .tooltip("Display-only waveform vertical zoom (1×–16×)");
                            let btn = if z > 1.01 { btn.outline() } else { btn.ghost() };
                            row.child(btn.on_click(cx.listener(|this, _, _, cx| {
                                this.waveform_display_zoom =
                                    match this.waveform_display_zoom as u32 {
                                        1 => 2.0,
                                        2 => 4.0,
                                        4 => 8.0,
                                        8 => 16.0,
                                        _ => 1.0,
                                    };
                                this.reextract_waveform(cx);
                                cx.notify();
                            })))
                        })
                        .when(self.apply_gain_to_export && !self.loudness_active, |row| {
                            row.child(
                                Button::new("mpv-gain-dec")
                                    .ghost()
                                    .xsmall()
                                    .label("−1dB")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_gain_db =
                                            (this.export_gain_db - 1.0).clamp(-24.0, 12.0);
                                        this.sync_mpv_export_gain();
                                        this.reextract_waveform(cx);
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: this.export_gain_db,
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mpv-gain-reset")
                                    .ghost()
                                    .xsmall()
                                    .label("0dB")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_gain_db = 0.0;
                                        this.sync_mpv_export_gain();
                                        this.reextract_waveform(cx);
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: 0.0,
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mpv-gain-inc")
                                    .ghost()
                                    .xsmall()
                                    .label("+1dB")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_gain_db =
                                            (this.export_gain_db + 1.0).clamp(-24.0, 12.0);
                                        this.sync_mpv_export_gain();
                                        this.reextract_waveform(cx);
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: this.export_gain_db,
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(self.is_image_sequence, |row| {
                            let cur_fps = self.image_sequence_fps;
                            let item_id_opt = self.active_item_id;
                            row.child(
                                div()
                                    .ml_2()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Seq FPS:"),
                                    )
                                    .children(
                                        [23.976, 24.0, 25.0, 29.97, 30.0, 50.0, 60.0]
                                            .into_iter()
                                            .map(|fps| {
                                                let active = (cur_fps - fps).abs() < 0.05;
                                                let lbl = if (fps - fps.round()).abs() < 0.01 {
                                                    format!("{:.0}", fps)
                                                } else {
                                                    format!("{fps:.2}")
                                                };
                                                let b = Button::new(SharedString::from(format!(
                                                    "mpv-seqfps-{lbl}"
                                                )))
                                                .xsmall()
                                                .label(lbl);
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.image_sequence_fps = fps;
                                                    if let Some(iid) = item_id_opt {
                                                        cx.emit(
                                                            MpvPreviewEvent::ImageSequenceFpsChanged {
                                                                item_id: iid,
                                                                fps,
                                                            },
                                                        );
                                                    }
                                                    cx.notify();
                                                }))
                                            }),
                                    ),
                            )
                        }),
                )
            }),
                    )
                    // Floating downward dropdown menu for Audio / Subtitle track switching
                    // (zero layout shift and opens below the HUD so it never overlaps Metal video)
                    .when(self.open_track_menu == Some(PreviewTrackMenu::Audio), |el| {
                        let labels = self.audio_track_labels.clone();
                        let count = self.audio_track_count;
                        let sel = self.selected_audio_track;
                        el.child(
                            div()
                                .id("mpv-audio-dropdown")
                                .absolute()
                                .top(px(28.0))
                                .left_0()
                                .min_w(px(210.0))
                                .max_w(px(340.0))
                                .max_h(px(150.0))
                                .overflow_y_scroll()
                                .occlude()
                                .p_1()
                                .rounded(design::radius::MD)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children((1..=count).map(|idx| {
                                    let is_active =
                                        sel == Some(idx) || (sel.is_none() && idx == 1);
                                    let name = labels
                                        .get(idx - 1)
                                        .cloned()
                                        .unwrap_or_else(|| format!("Track #{idx}"));
                                    div()
                                        .id(SharedString::from(format!("mpv-aud-opt-{idx}")))
                                        .w_full()
                                        .px_2()
                                        .py_1()
                                        .rounded(design::radius::SM)
                                        .bg(if is_active {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_audio_track(Some(idx), cx);
                                        }))
                                        .child(
                                            div().w(px(12.0)).when(is_active, |c| {
                                                c.child(icon(AmcIcon::Check, 12.0, rgb(0x60a5fa)))
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_active {
                                                    rgb(0xf4f4f5)
                                                } else {
                                                    rgb(0xd4d4d8)
                                                })
                                                .truncate()
                                                .child(name),
                                        )
                                }))
                                .child({
                                    let is_off = sel == Some(0);
                                    div()
                                        .id("mpv-aud-opt-off")
                                        .w_full()
                                        .px_2()
                                        .py_1()
                                        .rounded(design::radius::SM)
                                        .bg(if is_off {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.select_audio_track(Some(0), cx);
                                        }))
                                        .child(
                                            div().w(px(12.0)).when(is_off, |c| {
                                                c.child(icon(AmcIcon::Check, 12.0, rgb(0x60a5fa)))
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_off {
                                                    rgb(0xf4f4f5)
                                                } else {
                                                    rgb(0xa1a1aa)
                                                })
                                                .child("Off (No Audio)"),
                                        )
                                }),
                        )
                    })
                    .when(self.open_track_menu == Some(PreviewTrackMenu::Subtitle), |el| {
                        let labels = self.subtitle_track_labels.clone();
                        let count = self.subtitle_track_count;
                        let sel = self.selected_subtitle_track;
                        el.child(
                            div()
                                .id("mpv-sub-dropdown")
                                .absolute()
                                .top(px(28.0))
                                .left(px(88.0))
                                .min_w(px(190.0))
                                .max_w(px(320.0))
                                .max_h(px(150.0))
                                .overflow_y_scroll()
                                .occlude()
                                .p_1()
                                .rounded(design::radius::MD)
                                .bg(design::surface::POPOVER)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::STRONG)
                                .shadow(design::shadow::popover())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child({
                                    let is_off = sel.is_none();
                                    div()
                                        .id("mpv-sub-opt-off")
                                        .w_full()
                                        .px_2()
                                        .py_1()
                                        .rounded(design::radius::SM)
                                        .bg(if is_off {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.select_subtitle_track(None, cx);
                                        }))
                                        .child(
                                            div().w(px(12.0)).when(is_off, |c| {
                                                c.child(icon(AmcIcon::Check, 12.0, rgb(0x60a5fa)))
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_off {
                                                    rgb(0xf4f4f5)
                                                } else {
                                                    rgb(0xa1a1aa)
                                                })
                                                .child("Off"),
                                        )
                                })
                                .children((1..=count).map(|idx| {
                                    let is_active = sel == Some(idx);
                                    let name = labels
                                        .get(idx - 1)
                                        .cloned()
                                        .unwrap_or_else(|| format!("Sub #{idx}"));
                                    div()
                                        .id(SharedString::from(format!("mpv-sub-opt-{idx}")))
                                        .w_full()
                                        .px_2()
                                        .py_1()
                                        .rounded(design::radius::SM)
                                        .bg(if is_active {
                                            design::chip::BLUE.bg
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_subtitle_track(Some(idx), cx);
                                        }))
                                        .child(
                                            div().w(px(12.0)).when(is_active, |c| {
                                                c.child(icon(AmcIcon::Check, 12.0, rgb(0x60a5fa)))
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_active {
                                                    rgb(0xf4f4f5)
                                                } else {
                                                    rgb(0xd4d4d8)
                                                })
                                                .truncate()
                                                .child(name),
                                        )
                                })),
                        )
                    }),
            )
    }
}

impl Drop for MpvPreviewView {
    fn drop(&mut self) {
        self._poll_task = None;
        if let Some(player) = self.player.take() {
            if let Ok(guard) = player.try_lock() {
                let _ = guard.set_paused(true);
                let _ = guard.stop();
            }
            // Drop `MpvPlayer` off the UI thread so `mpv_terminate_destroy` + MoltenVK teardown
            // never stall AppKit/GPUI (`MetalLayerKeepalive` dispatches `objc_release` to main).
            std::thread::spawn(move || {
                if let Ok(guard) = player.lock() {
                    let _ = guard.set_paused(true);
                    let _ = guard.stop();
                }
                drop(player);
            });
        }
        #[cfg(target_os = "macos")]
        if let Some(host) = self.metal_host.take() {
            host.set_hidden(true);
        }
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

    #[::core::prelude::v1::test]
    fn timecode_display_mode_formats_and_cycles() {
        assert_eq!(TimecodeDisplayMode::Smpte.next(), TimecodeDisplayMode::SourceTimecode);
        assert_eq!(TimecodeDisplayMode::SourceTimecode.next(), TimecodeDisplayMode::Frames);
        assert_eq!(TimecodeDisplayMode::Frames.next(), TimecodeDisplayMode::Smpte);

        assert_eq!(TimecodeDisplayMode::Smpte.format_position(65.5, 25.0), "00:01:05:12");
        assert_eq!(
            TimecodeDisplayMode::SourceTimecode.format_position_with_source(
                10.0,
                25.0,
                Some("01:00:00:00")
            ),
            "SRC 01:00:10:00"
        );
        assert_eq!(TimecodeDisplayMode::Frames.format_position(2.0, 25.0), "F 50");
    }

    #[::core::prelude::v1::test]
    fn crop_drag_move_and_locked_aspect_resize_clamp_safely() {
        let start = CropRect::centered_for_aspect(1920, 1080, CropAspectPreset::Ratio1x1).unwrap();
        let moved = apply_crop_drag(CropDragMode::Move, &start, 10.0, -5.0, 16.0 / 9.0);
        assert!((moved.x + moved.width - 1.0).abs() < 1e-6);
        assert!((moved.y - 0.0).abs() < 1e-6);

        let resized = apply_crop_drag(CropDragMode::ResizeSE, &start, -0.2, -0.1, 16.0 / 9.0);
        assert!(resized.width >= 0.08 && resized.height >= 0.08);
        assert!(resized.x + resized.width <= 1.0 + 1e-6);
        assert!(resized.y + resized.height <= 1.0 + 1e-6);
        // Preserves 1:1 aspect ratio in pixel space
        let px_aspect = (resized.width * 1920.0) / (resized.height * 1080.0);
        assert!((px_aspect - 1.0).abs() < 0.02);

        // Edge resize adjusts single edge cleanly
        let free = CropRect {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            preset: None,
        };
        let edge_e = apply_crop_drag(CropDragMode::ResizeE, &free, -0.2, 0.0, 16.0 / 9.0);
        assert!((edge_e.width - 0.6).abs() < 1e-6);
        assert!((edge_e.height - 0.8).abs() < 1e-6);

        // Alt/Option center-scaling preserves crop center symmetrically
        let centered = apply_crop_drag_with_options(
            CropDragMode::ResizeSE,
            &free,
            -0.1,
            -0.1,
            16.0 / 9.0,
            false,
            true,
        );
        let orig_cx = free.x + free.width * 0.5;
        let orig_cy = free.y + free.height * 0.5;
        let new_cx = centered.x + centered.width * 0.5;
        let new_cy = centered.y + centered.height * 0.5;
        assert!((orig_cx - new_cx).abs() < 1e-6);
        assert!((orig_cy - new_cy).abs() < 1e-6);
        assert!((centered.width - 0.6).abs() < 1e-6);
        assert!((centered.height - 0.6).abs() < 1e-6);

        // Regression: dragging near x0=0.92 / y0=0.92 (where 1.0_f64 - 0.92 < 0.08 in IEEE-754)
        // and extreme small/edge crops must never panic in f64::clamp.
        let edge_crop = CropRect {
            x: 0.95,
            y: 0.95,
            width: 0.04,
            height: 0.04,
            preset: Some(CropAspectPreset::Ratio1x1),
        };
        for mode in [
            CropDragMode::ResizeN,
            CropDragMode::ResizeS,
            CropDragMode::ResizeW,
            CropDragMode::ResizeE,
            CropDragMode::ResizeNW,
            CropDragMode::ResizeNE,
            CropDragMode::ResizeSW,
            CropDragMode::ResizeSE,
        ] {
            let r = apply_crop_drag_with_options(mode, &edge_crop, 0.5, 0.5, 16.0 / 9.0, true, false);
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.width <= 1.0 + 1e-6 && r.y + r.height <= 1.0 + 1e-6);
            let c = apply_crop_drag_with_options(mode, &edge_crop, 0.5, 0.5, 16.0 / 9.0, false, true);
            assert!(c.x >= 0.0 && c.y >= 0.0 && c.x + c.width <= 1.0 + 1e-6 && c.y + c.height <= 1.0 + 1e-6);
        }
    }
}
