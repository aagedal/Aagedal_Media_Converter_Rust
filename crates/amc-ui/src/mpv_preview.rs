use crate::design;
use crate::icons::{AmcIcon, icon};
#[cfg(target_os = "macos")]
use crate::macos_metal::{LayerPlacement, MacMetalVideoHost};
use crate::queue_card::render_draggable_file_chip;
use amc_core::{
    AudioMeterSample, AudioMeterTrack, AudioSpectrumTrack, Chapter, CropAspectPreset, CropRect,
    KeyframeIndex, MAX_METER_CHANNELS, METER_FLOOR_DB, MediaAdjustments, PlaybackLoudnessSnapshot,
    FrequencyDistribution, QueueItemId, SPECTRUM_BANDS, ShortcutCommand, ShortcutMap, ShortcutScope, TrimPlan,
    CropEditor, CropHandle, EnvelopeLayout, TrimEditor, WaveformAmplitudeScale, WaveformEnvelope,
    crop_output_size, envelope_columns,
    db_to_meter_fraction, format_duration, format_timecode, meter_channel_labels,
    offset_timecode_by_seconds, parse_timecode_jump,
};
use amc_media::{
    MpvPlayer, MpvState, extract_audio_meter_track_for_stream,
    extract_audio_spectrum_track_for_stream, extract_filmstrip_png,
    decode_waveform_envelopes, extract_playback_lufs_timeline_for_stream, probe_keyframes,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Playback rates offered for image sequences (Swift `PreviewTrimControls.commonFrameRates`).
const IMAGE_SEQUENCE_FRAME_RATES: [f64; 11] =
    [12.0, 15.0, 23.976, 24.0, 25.0, 29.97, 30.0, 48.0, 50.0, 59.94, 60.0];

/// Export volume range shared with the inspector and libmpv (Swift `MediaAdjustments.audioGainRange`).
const EXPORT_GAIN_MIN_DB: f64 = -30.0;
const EXPORT_GAIN_MAX_DB: f64 = 24.0;
/// Display-only waveform enlargement range for the volume line, about 1× to 16×.
const WAVEFORM_DISPLAY_MAX_DB: f64 = 24.0;

/// The trim timeline's volume line (Swift `WaveformVolumeLine`): a level in decibels on a fixed
/// −30…+24 dB axis over the waveform. With export off it only enlarges the waveform; with export
/// on it sets the item's volume.
#[derive(Debug, Clone, Copy, PartialEq)]
struct VolumeLine {
    decibels: f64,
    min_db: f64,
    max_db: f64,
    applies_to_export: bool,
    /// False while loudness normalization would undo an export volume.
    enabled: bool,
}

impl VolumeLine {
    fn gain(decibels: f64) -> f64 {
        10f64.powf(decibels / 20.0)
    }

    /// Vertical position as a fraction of the waveform height, from the top.
    fn fraction(decibels: f64) -> f64 {
        let clamped = decibels.clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB);
        (EXPORT_GAIN_MAX_DB - clamped) / (EXPORT_GAIN_MAX_DB - EXPORT_GAIN_MIN_DB)
    }

    /// The level for a vertical position, in half-decibel steps so 0 dB is easy to hit.
    fn decibels_at_fraction(&self, fraction: f64) -> f64 {
        let raw = EXPORT_GAIN_MAX_DB - fraction * (EXPORT_GAIN_MAX_DB - EXPORT_GAIN_MIN_DB);
        ((raw * 2.0).round() / 2.0).clamp(self.min_db, self.max_db)
    }

    /// Level a double-click resets to: 0 dB, or the nearest end of the range.
    fn reset_decibels(&self) -> f64 {
        0f64.clamp(self.min_db, self.max_db)
    }

    fn label(&self) -> String {
        if self.applies_to_export {
            let rounded = (self.decibels * 10.0).round() / 10.0;
            let sign = if rounded > 0.0 {
                "+"
            } else if rounded < 0.0 {
                "−"
            } else {
                ""
            };
            format!("{sign}{} dB", trim_decimal(rounded.abs()))
        } else {
            format!("{}×", trim_decimal((Self::gain(self.decibels) * 10.0).round() / 10.0))
        }
    }
}

/// Formats with at most one decimal and no trailing ".0".
fn trim_decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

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

/// Trim timeline section heights (Swift `TrimTimelineView`).
const TIMELINE_FILMSTRIP_H: f32 = 72.0;
const TIMELINE_WAVEFORM_H: f32 = 66.0;
const TIMELINE_COMBINED_H: f32 = TIMELINE_FILMSTRIP_H + TIMELINE_WAVEFORM_H;
const TIMELINE_COMPACT_H: f32 = 24.0;
/// Timeline height the fixed viewport heights were sized around; a taller timeline takes
/// its extra height from the viewport so the preview sheet keeps its overall height.
const TIMELINE_LEGACY_H: f32 = 52.0;

/// `(filmstrip, waveform)` heights of the trim timeline (Swift `TrimTimelineView.body`): a
/// 72 px filmstrip stacked above a 66 px waveform, with the waveform spanning the combined
/// height for audio-only clips. Compact mode (also used while the crop panel is open, as
/// Swift's `PreviewTrimControls` does) shows only the scrub bar. The "Strip" layer (a Rust
/// extra) shows the filmstrip alone.
fn timeline_sections(has_video: bool, layer: TimelineLayer, compact: bool) -> (f32, f32) {
    if compact {
        return (0.0, 0.0);
    }
    let filmstrip = has_video && layer != TimelineLayer::Waveform;
    match (filmstrip, layer) {
        (true, TimelineLayer::Filmstrip) => (TIMELINE_FILMSTRIP_H, 0.0),
        (true, _) => (TIMELINE_FILMSTRIP_H, TIMELINE_WAVEFORM_H),
        (false, _) => (0.0, TIMELINE_COMBINED_H),
    }
}

/// Centered caption for a timeline section whose asset is missing (Swift
/// `TrimTimelineView.placeholderSection`).
fn timeline_placeholder(text: &'static str, color: Hsla) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0))
        .text_color(color)
        .child(text)
}

/// Swift `WaveformEnvelopeView` colours: a pink peak outline, a lighter RMS core and yellow
/// caps where the gained audio would clip.
const WAVE_PEAK_COLOR: u32 = 0xff2e78;
const WAVE_RMS_COLOR: u32 = 0xff9ec2;
const WAVE_CLIP_COLOR: u32 = 0xffd91a;

/// What the trim waveform draws this frame.
struct WaveformPaintInput {
    envelopes: Arc<Vec<WaveformEnvelope>>,
    /// Seconds the timeline spans.
    duration: f64,
    gain: f64,
    scale: WaveformAmplitudeScale,
    /// Marks clipping while the volume line sets the export volume.
    marks_clipping: bool,
}

struct WaveformLanePaint {
    peak: Option<gpui_kit::Path>,
    rms: Option<gpui_kit::Path>,
    clips: Vec<Bounds<Pixels>>,
}

/// Built waveform paths, reused while the envelopes, bounds, density and scale are unchanged,
/// so playback ticks don't rebuild thousands of points per lane.
struct WaveformPaintCache {
    envelopes: Arc<Vec<WaveformEnvelope>>,
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    key: (u64, u64, WaveformAmplitudeScale, bool),
    lanes: Vec<WaveformLanePaint>,
}

/// A closed band from the upper edge, left to right, back along the lower edge.
fn waveform_band(upper: &[Point<Pixels>], lower: &[Point<Pixels>]) -> Option<gpui_kit::Path> {
    if upper.len() < 2 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    let outline: Vec<Point<Pixels>> = upper.iter().chain(lower.iter().rev()).copied().collect();
    builder.add_polygon(&outline, true);
    builder.build().ok()
}

/// Lays one envelope out per stacked lane, one column per device pixel.
fn build_waveform_lanes(
    input: &WaveformPaintInput,
    bounds: Bounds<Pixels>,
    scale_factor: f32,
) -> Vec<WaveformLanePaint> {
    let lanes = input.envelopes.len().max(1);
    let width = f32::from(bounds.size.width);
    let lane_height = f32::from(bounds.size.height) / lanes as f32;
    let origin_x = f32::from(bounds.origin.x);
    input
        .envelopes
        .iter()
        .enumerate()
        .map(|(lane, envelope)| {
            let layout = EnvelopeLayout {
                width,
                height: lane_height,
                pixel: 1.0 / scale_factor.max(1.0),
                source_start: 0.0,
                duration: input.duration,
                gain: input.gain,
                scale: input.scale,
            };
            let top = f32::from(bounds.origin.y) + lane as f32 * lane_height;
            let columns = envelope_columns(envelope, &layout);
            let centre = |x: f32| origin_x + x + layout.pixel / 2.0;
            let at = |x: f32, y: f32| point(px(centre(x)), px(top + y));
            let peak_top: Vec<_> = columns.iter().map(|c| at(c.x, c.peak_top)).collect();
            let peak_bottom: Vec<_> = columns.iter().map(|c| at(c.x, c.peak_bottom)).collect();
            let rms = columns
                .iter()
                .map(|c| c.rms.map(|(t, b)| (at(c.x, t), at(c.x, b))))
                .collect::<Option<Vec<_>>>()
                .and_then(|points| {
                    let (upper, lower): (Vec<_>, Vec<_>) = points.into_iter().unzip();
                    waveform_band(&upper, &lower)
                });
            let mut clips = Vec::new();
            if input.marks_clipping {
                let cap = layout.clip_cap();
                let mid = lane_height / 2.0;
                let half = layout.half_height();
                for column in columns.iter().filter(|c| c.clipped) {
                    let x = px(origin_x + column.x);
                    let size = size(px(layout.pixel), px(cap));
                    clips.push(Bounds::new(point(x, px(top + mid - half)), size));
                    clips.push(Bounds::new(point(x, px(top + mid + half - cap)), size));
                }
            }
            WaveformLanePaint {
                peak: waveform_band(&peak_top, &peak_bottom),
                rms,
                clips,
            }
        })
        .collect()
}

fn paint_waveform(
    input: &WaveformPaintInput,
    cache: &RefCell<Option<WaveformPaintCache>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let scale_factor = window.scale_factor();
    let key = (
        input.duration.to_bits(),
        input.gain.to_bits(),
        input.scale,
        input.marks_clipping,
    );
    let mut cache = cache.borrow_mut();
    let fresh = cache.as_ref().is_some_and(|cached| {
        Arc::ptr_eq(&cached.envelopes, &input.envelopes)
            && cached.bounds == bounds
            && cached.scale_factor == scale_factor
            && cached.key == key
    });
    if !fresh {
        *cache = Some(WaveformPaintCache {
            envelopes: input.envelopes.clone(),
            bounds,
            scale_factor,
            key,
            lanes: build_waveform_lanes(input, bounds, scale_factor),
        });
    }
    let Some(cached) = cache.as_ref() else {
        return;
    };
    let (peak, rms, clip): (Hsla, Hsla, Hsla) = (
        rgb(WAVE_PEAK_COLOR).into(),
        rgb(WAVE_RMS_COLOR).into(),
        rgb(WAVE_CLIP_COLOR).into(),
    );
    for lane in &cached.lanes {
        if let Some(path) = &lane.peak {
            window.paint_path(path.clone(), peak);
        }
        if let Some(path) = &lane.rms {
            window.paint_path(path.clone(), rms);
        }
        for cap in &lane.clips {
            window.paint_quad(fill(*cap, clip));
        }
    }
}

/// Waveform lane names from the FFmpeg channel layout (Swift
/// `NativeWaveformRenderer.channelNames`).
fn waveform_channel_names(count: usize, layout: Option<&str>) -> Vec<String> {
    let known: &[&str] = match layout.map(str::to_ascii_lowercase).as_deref() {
        Some("mono") => &["Mono"],
        Some("stereo") => &["Left", "Right"],
        Some("2.1") => &["Left", "Right", "LFE"],
        Some("3.0") => &["Left", "Right", "Center"],
        Some("3.0(back)") => &["Left", "Right", "Back Center"],
        Some("3.1") => &["Left", "Right", "Center", "LFE"],
        Some("4.0") => &["Left", "Right", "Center", "Back Center"],
        Some("quad") => &["Left", "Right", "Back Left", "Back Right"],
        Some("quad(side)") => &["Left", "Right", "Side Left", "Side Right"],
        Some("5.0") => &["Left", "Right", "Center", "Back Left", "Back Right"],
        Some("5.0(side)") => &["Left", "Right", "Center", "Side Left", "Side Right"],
        Some("5.1") => &["Left", "Right", "Center", "LFE", "Back Left", "Back Right"],
        Some("5.1(side)") => &["Left", "Right", "Center", "LFE", "Side Left", "Side Right"],
        Some("6.1") => &["Left", "Right", "Center", "LFE", "Back Center", "Side Left", "Side Right"],
        Some("7.1") => &[
            "Left", "Right", "Center", "LFE", "Back Left", "Back Right", "Side Left", "Side Right",
        ],
        Some("7.1(wide)") => &[
            "Left",
            "Right",
            "Center",
            "LFE",
            "Back Left",
            "Back Right",
            "Front Left of Center",
            "Front Right of Center",
        ],
        _ => &[],
    };
    if known.len() == count {
        return known.iter().map(|name| (*name).to_string()).collect();
    }
    match count {
        1 => vec!["Mono".to_string()],
        2 => vec!["Left".to_string(), "Right".to_string()],
        _ => (1..=count).map(|n| format!("Channel {n}")).collect(),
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
    /// Alt/Option+drag on either trim handle grows or shrinks In and Out evenly around the
    /// range's center, starting from `orig_start..orig_end`.
    SymmetricTrim {
        orig_start: f64,
        orig_end: f64,
        from_start: bool,
    },
}

/// Trim and seek position for a timeline drag at `target` seconds, through the shared frame-grid
/// rules (Swift `TrimTimelineView` gestures with `TrimEditor`). `None` for drags that only scrub.
pub(crate) fn trim_drag_update(
    mode: TimelineDragMode,
    target: f64,
    trim: &TrimPlan,
    editor: &TrimEditor,
) -> Option<(TrimPlan, f64)> {
    let current = (trim.start, trim.end);
    let (range, seek) = match mode {
        TimelineDragMode::None | TimelineDragMode::Scrub => return None,
        TimelineDragMode::TrimIn => {
            let start = editor.start(target, trim.end.unwrap_or(editor.duration()));
            (editor.setting_in(start, trim.end), start)
        }
        TimelineDragMode::TrimOut => {
            let end = editor.end(target, trim.start.unwrap_or(0.0));
            (editor.setting_out(end, trim.start), end)
        }
        TimelineDragMode::PaintRange { anchor_secs } => {
            let (start, end) = editor.select_range(anchor_secs, target);
            (editor.setting_range(start, end, current), editor.snap(target))
        }
        TimelineDragMode::SlideWindow {
            anchor_secs,
            orig_start,
            orig_end,
        } => {
            let (start, end) = editor.slid(orig_start, orig_end, target - anchor_secs);
            (editor.setting_range(start, end, current), target)
        }
        TimelineDragMode::SymmetricTrim {
            orig_start,
            orig_end,
            from_start,
        } => {
            let growth = if from_start {
                orig_start - target
            } else {
                target - orig_end
            };
            let (start, end) = editor.symmetric(orig_start, orig_end, growth);
            // Show the frame under the dragged handle.
            let seek = if from_start { start } else { end };
            (editor.setting_range(start, end, current), seek)
        }
    };
    let next = TrimPlan {
        start: range.0,
        end: range.1,
    };
    Some((next, editor.clamped_time(seek)))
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

    pub(crate) fn setting(self) -> amc_core::PlayerTimecodeDisplayMode {
        match self {
            Self::Smpte => amc_core::PlayerTimecodeDisplayMode::RelativeSmpte,
            Self::SourceTimecode => amc_core::PlayerTimecodeDisplayMode::SourceTimecode,
            Self::Frames => amc_core::PlayerTimecodeDisplayMode::Frames,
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

/// Aspect lock stored on a saved crop (`None` = Free; legacy `Original` also reads as Free).
fn crop_aspect_lock(crop: Option<&CropRect>) -> Option<CropAspectPreset> {
    crop.and_then(|c| c.preset)
        .filter(|p| *p != CropAspectPreset::Original)
}

/// Trim-view commands that edit the crop box and so only run while the crop tool is open.
fn is_crop_tool_command(cmd: ShortcutCommand) -> bool {
    matches!(
        cmd,
        ShortcutCommand::PreviewResetCrop
            | ShortcutCommand::PreviewCropFree
            | ShortcutCommand::PreviewCrop21x9
            | ShortcutCommand::PreviewCrop16x9
            | ShortcutCommand::PreviewCrop3x2
            | ShortcutCommand::PreviewCrop4x3
            | ShortcutCommand::PreviewCrop1x1
            | ShortcutCommand::PreviewCrop3x4
            | ShortcutCommand::PreviewCrop2x3
            | ShortcutCommand::PreviewCrop9x16
            | ShortcutCommand::PreviewCropLarger
            | ShortcutCommand::PreviewCropSmaller
            | ShortcutCommand::PreviewMoveCropLeft
            | ShortcutCommand::PreviewMoveCropRight
            | ShortcutCommand::PreviewMoveCropUp
            | ShortcutCommand::PreviewMoveCropDown
    )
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
        /// "Apply volume to export" is on (it can be on at 0 dB).
        enabled: bool,
    },
    /// The display-only waveform enlargement changed (saved as a setting).
    WaveformDisplayGainChanged(f64),
    /// The per-item loop flag changed (Swift `VideoItem.loopPlayback`).
    LoopPlaybackChanged {
        item_id: QueueItemId,
        loop_playback: bool,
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
            // Per-channel sample peak and RMS readouts in dBFS (Swift `AudioMeterView`).
            .child(
                div()
                    .w(px(34.0))
                    .text_right()
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(if peak_db >= -1.0 {
                        Hsla::from(rgb(0xf87171))
                    } else {
                        Hsla::from(rgb(0xe4e4e7))
                    })
                    .child(meter_reading(peak_db)),
            )
            .child(
                div()
                    .w(px(34.0))
                    .text_right()
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(muted)
                    .child(meter_reading(rms_db)),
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
        .child(
            div()
                .flex()
                .justify_end()
                .gap_1()
                .text_size(px(9.0))
                .font_family(mono_font.clone())
                .text_color(muted)
                .child(div().child("Source dBFS"))
                .child(div().w(px(34.0)).text_right().child("peak"))
                .child(div().w(px(34.0)).text_right().child("RMS")),
        )
        .children((0..ch_n).map(|ch| {
            let lbl = labels.get(ch).copied().unwrap_or("Ch");
            meter_bar(lbl, sample.rms_db(ch), sample.peak_db(ch), peak_hold_db[ch])
        }))
        .into_any_element()
}

/// A meter reading in dBFS with one decimal, or "−∞" at the meter floor (Swift
/// `AudioMeterView.reading`).
fn meter_reading(db: f32) -> String {
    if !db.is_finite() || db <= METER_FLOOR_DB + 0.05 {
        "−∞".to_string()
    } else {
        format!("{db:.1}")
    }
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
                        // Leaves room for the label, peak and RMS rows under each bar.
                        .pb(px(46.0))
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
                                .h(px(11.0))
                                .text_size(px(9.0))
                                .font_family(mono_font.clone())
                                .text_color(muted)
                                .child(lbl),
                        )
                        // Per-channel sample peak and RMS in dBFS (Swift `AudioMeterView`).
                        .child(
                            div()
                                .h(px(11.0))
                                .text_size(px(8.0))
                                .font_family(mono_font.clone())
                                .text_color(if peak_db >= -1.0 {
                                    Hsla::from(rgb(0xf87171))
                                } else {
                                    Hsla::from(rgb(0xe4e4e7))
                                })
                                .child(meter_reading(peak_db)),
                        )
                        .child(
                            div()
                                .h(px(11.0))
                                .text_size(px(8.0))
                                .font_family(mono_font.clone())
                                .text_color(muted)
                                .child(meter_reading(rms_db)),
                        )
                })),
        )
        .into_any_element()
}

pub(crate) use crate::player_core::PendingScrubState;
pub use crate::player_core::{
    mpv_bgra_frame_to_render_image, mpv_frame_to_render_image, png_bytes_to_render_image,
};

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
    /// True while the filmstrip or the waveform for the loaded clip is still being extracted.
    filmstrip_pending: bool,
    waveform_pending: bool,
    /// Peak and RMS envelope per channel lane of the active audio stream.
    waveform: Option<Arc<Vec<WaveformEnvelope>>>,
    /// True while `waveform` is a snapshot of a decode still running (Swift
    /// `nativeChannelWaveformIsPartial`), so the waveform draws in.
    waveform_partial: bool,
    waveform_cancel: Option<Arc<AtomicBool>>,
    /// Built waveform paths, reused while the envelopes, bounds and scale stay the same.
    waveform_paint_cache: Rc<RefCell<Option<WaveformPaintCache>>>,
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
    /// FFmpeg channel layout per audio stream, for waveform lane names.
    audio_track_layouts: Vec<Option<String>>,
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
    /// Probed duration of the loaded clip (0 when unknown), used while mpv has none yet.
    metadata_duration: f64,
    waveform_generation: u64,
    audio_asset_generation: u64,
    /// Display-only waveform enlargement set by the volume line while export is off (0…+24 dB).
    waveform_display_gain_db: f64,
    crop_editing: bool,
    last_adjustments: Option<MediaAdjustments>,
    crop_drag: Option<(CropHandle, Point<Pixels>, CropRect)>,
    /// Ratio captured when Shift is first held during a free-form crop drag.
    crop_shift_ratio: Option<f64>,
    /// Aspect ratio chosen in the crop controls; `None` is Free (Swift `selectedCropAspectRatio`).
    crop_aspect: Option<CropAspectPreset>,
    /// X / Y / W / H pixel fields of the crop controls.
    crop_inputs: [Entity<InputState>; 4],
    /// Pixel values last written into `crop_inputs`, so drags and shortcuts keep them current.
    crop_input_values: Option<[i64; 4]>,
    _crop_input_subs: Vec<Subscription>,
    crop_alt_active: bool,
    display_aspect_ratio: Option<f64>,
    compact_timeline: bool,
    waveform_log_scale: bool,
    /// Band spacing for the visualizer spectrum (Settings › Audio Waveform › Distribution).
    spectrum_distribution: FrequencyDistribution,
    apply_gain_to_export: bool,
    export_gain_db: f64,
    loudness_active: bool,
    last_ffmpeg_path: Option<PathBuf>,
    has_alpha: bool,
    /// False for audio-only media: black viewport, no crop tool, no still capture (Swift
    /// `item.hasVideoStream`).
    has_video: bool,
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
    /// Video frame rate for the trim grid; `None` for audio-only or unknown-rate media.
    trim_fps: Option<f64>,
    source_dimensions: Option<(u32, u32)>,
    trim: TrimPlan,
    crop: Option<CropRect>,
    /// Tracks the latest painted bounds of the filmstrip timeline for accurate click/drag.
    timeline_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Waveform section of the timeline, for mapping volume-line drags.
    waveform_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Tracks the latest painted bounds of the video viewport for interactive crop dragging.
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    _poll_task: Option<Task<()>>,
}

impl EventEmitter<MpvPreviewEvent> for MpvPreviewView {}

impl MpvPreviewView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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

        let crop_inputs = ["X", "Y", "W", "H"].map(|label| {
            cx.new(|cx| InputState::new(window, cx).placeholder(label))
        });
        // Pixel fields apply on Return and when focus leaves the field (Swift `CropControlsView`).
        let crop_input_subs = crop_inputs
            .iter()
            .enumerate()
            .map(|(field, input)| {
                cx.subscribe_in(input, window, move |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        this.apply_crop_pixel_inputs(field, cx);
                    }
                })
            })
            .collect();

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
            filmstrip_pending: false,
            waveform_pending: false,
            waveform: None,
            waveform_partial: false,
            waveform_cancel: None,
            waveform_paint_cache: Rc::default(),
            audio_meter: None,
            audio_spectrum: None,
            session_lufs: None,
            show_spectrum: false,
            show_session_lufs: false,
            show_audio_meter: true,
            loop_enabled: false,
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
            audio_track_layouts: Vec::new(),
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
            metadata_duration: 0.0,
            waveform_generation: 0,
            audio_asset_generation: 0,
            waveform_display_gain_db: 0.0,
            crop_editing: false,
            last_adjustments: None,
            crop_drag: None,
            crop_shift_ratio: None,
            crop_aspect: None,
            crop_inputs,
            crop_input_values: None,
            _crop_input_subs: crop_input_subs,
            crop_alt_active: false,
            display_aspect_ratio: None,
            compact_timeline: false,
            waveform_log_scale: false,
            spectrum_distribution: FrequencyDistribution::default(),
            apply_gain_to_export: false,
            export_gain_db: 0.0,
            loudness_active: false,
            last_ffmpeg_path: None,
            has_alpha: false,
            has_video: true,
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
            trim_fps: None,
            source_dimensions: None,
            trim: TrimPlan::default(),
            crop: None,
            timeline_bounds: Rc::new(Cell::new(Bounds::default())),
            waveform_bounds: Rc::new(Cell::new(Bounds::default())),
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
        cx.notify();
    }

    /// Band spacing for the next spectrum extraction; the current clip keeps its spectrum.
    pub fn set_spectrum_distribution(&mut self, distribution: FrequencyDistribution) {
        self.spectrum_distribution = distribution;
    }

    pub fn set_export_gain_state(
        &mut self,
        gain_db: f64,
        enabled: bool,
        loudness_active: bool,
        cx: &mut Context<Self>,
    ) {
        self.export_gain_db = gain_db.clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB);
        // Export volume stays on while loudness normalization applies; the line is then dimmed
        // and playback ignores it (Swift `loudnessOverridesVolume`). It can be on at 0 dB.
        self.apply_gain_to_export = enabled || self.export_gain_db.abs() > 0.05;
        self.loudness_active = loudness_active;
        self.sync_mpv_export_gain();
        cx.notify();
    }

    /// Restores the saved display-only waveform enlargement (Swift `waveformVisualScale`).
    pub fn set_waveform_display_gain(&mut self, decibels: f64) {
        self.waveform_display_gain_db = if decibels.is_finite() {
            decibels.clamp(0.0, WAVEFORM_DISPLAY_MAX_DB)
        } else {
            0.0
        };
    }

    /// The volume line over the waveform: the export volume when it applies to export,
    /// otherwise the display-only enlargement.
    fn volume_line(&self) -> VolumeLine {
        if self.apply_gain_to_export {
            VolumeLine {
                decibels: self.export_gain_db,
                min_db: EXPORT_GAIN_MIN_DB,
                max_db: EXPORT_GAIN_MAX_DB,
                applies_to_export: true,
                enabled: !self.loudness_active,
            }
        } else {
            VolumeLine {
                decibels: self.waveform_display_gain_db,
                min_db: 0.0,
                max_db: WAVEFORM_DISPLAY_MAX_DB,
                applies_to_export: false,
                enabled: true,
            }
        }
    }

    /// Vertical waveform scale: the export gain while it applies, else the display enlargement.
    fn waveform_gain_scale(&self) -> f32 {
        let line = self.volume_line();
        if line.applies_to_export && !line.enabled {
            1.0
        } else {
            VolumeLine::gain(line.decibels).clamp(0.03, 16.0) as f32
        }
    }

    /// Moves the volume line while it is dragged; playback follows an export volume live.
    fn drag_volume_line(&mut self, fraction: f64, cx: &mut Context<Self>) {
        let line = self.volume_line();
        if !line.enabled {
            return;
        }
        let decibels = line.decibels_at_fraction(fraction);
        if (decibels - line.decibels).abs() < 0.01 {
            return;
        }
        if line.applies_to_export {
            self.export_gain_db = decibels;
            self.sync_mpv_export_gain();
        } else {
            self.waveform_display_gain_db = decibels;
        }
        cx.notify();
    }

    /// Saves the volume line once a drag or reset ends.
    fn commit_volume_line(&mut self, cx: &mut Context<Self>) {
        if self.volume_line().applies_to_export {
            if let Some(item_id) = self.active_item_id {
                cx.emit(MpvPreviewEvent::ExportGainChanged {
                    item_id,
                    gain_db: self.export_gain_db,
                    enabled: true,
                });
            }
        } else {
            cx.emit(MpvPreviewEvent::WaveformDisplayGainChanged(
                self.waveform_display_gain_db,
            ));
        }
        cx.notify();
    }

    fn finish_volume_line_drag(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.gain_dragging) {
            self.commit_volume_line(cx);
        }
    }

    /// Turns "Apply volume to export" on (at 0 dB) or off, like Swift's checkbox.
    fn set_volume_applies_to_export(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && self.loudness_active && !self.apply_gain_to_export {
            return;
        }
        self.apply_gain_to_export = on;
        self.export_gain_db = 0.0;
        self.sync_mpv_export_gain();
        if let Some(item_id) = self.active_item_id {
            cx.emit(MpvPreviewEvent::ExportGainChanged {
                item_id,
                gain_db: 0.0,
                enabled: on,
            });
        }
        cx.notify();
    }

    /// Gain playback hears: the export volume while it applies and loudness normalization does
    /// not override it, else none (Swift `previewGain`).
    fn playback_gain_db(&self) -> f64 {
        if self.apply_gain_to_export && !self.loudness_active {
            self.export_gain_db.clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB)
        } else {
            0.0
        }
    }

    fn sync_mpv_export_gain(&self) {
        if let Some(player) = &self.player
            && let Ok(p) = player.lock()
        {
            let _ = p.set_volume(self.volume_pct);
            let _ = p.set_volume_gain(self.playback_gain_db());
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
        let (Some(ffmpeg), Some(clip), Some(item_id)) = (
            self.last_ffmpeg_path.clone(),
            self.loaded_file.clone(),
            self.active_item_id,
        ) else {
            return;
        };
        let Some((audio_stream_index, channels)) = self.active_audio_stream_and_channels() else {
            self.cancel_waveform_decode();
            cx.notify();
            return;
        };
        self.start_waveform_decode(ffmpeg, clip, item_id, audio_stream_index, channels, cx);
    }

    /// Stops a running waveform decode and drops the current waveform.
    fn cancel_waveform_decode(&mut self) {
        if let Some(cancel) = self.waveform_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.waveform_generation = self.waveform_generation.wrapping_add(1);
        self.waveform = None;
        self.waveform_partial = false;
        self.waveform_pending = false;
        self.waveform_paint_cache.borrow_mut().take();
    }

    /// Decodes a peak and RMS envelope per channel, drawing the part decoded so far while the
    /// decode runs (Swift `PreviewAssetGenerator` partial channel waveforms).
    fn start_waveform_decode(
        &mut self,
        ffmpeg: PathBuf,
        clip: PathBuf,
        item_id: QueueItemId,
        audio_stream_index: Option<usize>,
        channels: u32,
        cx: &mut Context<Self>,
    ) {
        self.cancel_waveform_decode();
        let generation = self.waveform_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.waveform_cancel = Some(cancel.clone());
        self.waveform_pending = true;
        let duration = self.known_duration().unwrap_or(0.0);
        let latest: Arc<Mutex<Option<Vec<WaveformEnvelope>>>> = Arc::default();
        let latest_bg = latest.clone();
        let decode = cx.background_executor().spawn(async move {
            decode_waveform_envelopes(
                &ffmpeg,
                &clip,
                audio_stream_index,
                channels,
                duration,
                &cancel,
                |partial| {
                    if let Ok(mut slot) = latest_bg.lock() {
                        *slot = Some(partial);
                    }
                },
            )
        });
        let current = move |view: &Self| {
            view.waveform_generation == generation && view.active_item_id == Some(item_id)
        };
        cx.spawn(async move |this, cx| {
            let poll_this = this.clone();
            let poll = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    let partial = latest.lock().ok().and_then(|mut slot| slot.take());
                    let alive = poll_this
                        .update(cx, |view, cx| {
                            if !current(view) {
                                return false;
                            }
                            if let Some(partial) = partial {
                                view.waveform = Some(Arc::new(partial));
                                view.waveform_partial = true;
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            });
            let result = decode.await;
            drop(poll);
            let _ = this.update(cx, |view, cx| {
                if !current(view) {
                    return;
                }
                match result {
                    Ok(envelopes) => view.waveform = Some(Arc::new(envelopes)),
                    Err(err) => {
                        tracing::debug!("waveform decode failed: {err}");
                        view.waveform = None;
                    }
                }
                view.waveform_partial = false;
                view.waveform_pending = false;
                view.waveform_cancel = None;
                cx.notify();
            });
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
        let spectrum_distribution = self.spectrum_distribution;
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
                        spectrum_distribution,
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

    pub fn set_audio_track_layouts(&mut self, layouts: Vec<Option<String>>) {
        self.audio_track_layouts = layouts;
    }

    /// Names for the waveform lanes of the active audio stream.
    fn waveform_lane_names(&self, channels: u32) -> Vec<String> {
        let stream = self
            .selected_audio_track
            .and_then(|n| n.checked_sub(1))
            .unwrap_or(0);
        let layout = self.audio_track_layouts.get(stream).and_then(|l| l.as_deref());
        waveform_channel_names(channels as usize, layout)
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
                let _ = guard.set_volume_gain(self.playback_gain_db());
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

    /// Marks the next loaded clip as video or audio-only. Call before [`Self::load_item_at`].
    pub fn set_has_video(&mut self, has_video: bool, cx: &mut Context<Self>) {
        self.has_video = has_video;
        if !has_video {
            self.crop_editing = false;
        }
        cx.notify();
    }

    pub fn current_position_secs(&self) -> f64 {
        self.state.position.max(0.0)
    }

    pub fn sync_adjustments(&mut self, adjustments: Option<&MediaAdjustments>) {
        self.last_adjustments = adjustments.cloned();
        // The clip's export volume, as `set_export_gain_state` reads it, so an Inspector change
        // is heard and moves the volume line.
        self.export_gain_db = adjustments
            .map(|a| a.audio_gain_db.clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB))
            .unwrap_or(0.0);
        self.apply_gain_to_export = adjustments.is_some_and(MediaAdjustments::export_volume_on);
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let default_adj = MediaAdjustments::default();
            guard.apply_media_adjustments(adjustments.unwrap_or(&default_adj));
        }
        // `apply_media_adjustments` plays `audio_gain_db` as is; loudness normalization and an
        // off "Apply volume to export" must still silence it.
        self.sync_mpv_export_gain();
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
        self.trim_fps = fps.filter(|f| f.is_finite() && *f > 0.0);
        self.source_fps = self.trim_fps.unwrap_or(25.0);
        self.source_dimensions = dimensions;
        self.trim = trim.clone();
        self.crop_aspect = crop_aspect_lock(crop.as_ref());
        self.crop_input_values = None;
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
        self.cancel_waveform_decode();
        self.filmstrip_pending = false;
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.keyframes = KeyframeIndex::default();
        self.peak_hold_db = [METER_FLOOR_DB; MAX_METER_CHANNELS];
        self.open_track_menu = None;
        let start_pos = initial_seek_secs
            .filter(|t| t.is_finite() && *t >= 0.0)
            .or(trim.start);
        self.metadata_duration = duration.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
        self.state = MpvState {
            position: start_pos.unwrap_or(0.0),
            duration: self.metadata_duration,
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
                let _ = guard.set_playback_loop(
                    self.loop_enabled,
                    trim.start,
                    trim.end,
                    self.known_duration(),
                );
            }
        }

        // Generate filmstrip & audio waveform asynchronously on background threads (generation-guarded
        // so rapid clip stepping discards stale extractions instead of queuing redundant UI updates).
        if let Some(ffmpeg) = ffmpeg_path {
            let clip_path = path.to_path_buf();
            let ff_strip = ffmpeg.clone();
            let has_video = self.has_video;
            self.filmstrip_pending = has_video;
            self.waveform_pending = true;
            cx.spawn(async move |this, cx| {
                if !has_video {
                    return;
                }
                let strip = cx
                    .background_executor()
                    .spawn(async move {
                        extract_filmstrip_png(&ff_strip, &clip_path, duration, 8, 96, 54)
                            .ok()
                            .and_then(|png| png_bytes_to_render_image(&png))
                    })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    if view.load_generation == generation && view.active_item_id == Some(item_id) {
                        view.filmstrip = strip;
                        view.filmstrip_pending = false;
                        cx.notify();
                    }
                });
            })
            .detach();

            self.last_ffmpeg_path = Some(ffmpeg.clone());
            let initial_channels = self
                .audio_track_channels
                .first()
                .copied()
                .unwrap_or(2)
                .clamp(1, MAX_METER_CHANNELS as u32);
            self.start_waveform_decode(
                ffmpeg.clone(),
                path.to_path_buf(),
                item_id,
                None,
                initial_channels,
                cx,
            );

            let clip_meter = path.to_path_buf();
            let ffmpeg_spec = ffmpeg.clone();
            let spectrum_distribution = self.spectrum_distribution;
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
                            spectrum_distribution,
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
        if crop != self.crop {
            self.crop_aspect = crop_aspect_lock(crop.as_ref());
        }
        self.crop = crop;
        if let Some(player) = &self.player
            && let Ok(guard) = player.lock()
        {
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                trim.start,
                trim.end,
                self.known_duration(),
            );
        }
        cx.notify();
    }

    fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.loop_enabled = !self.loop_enabled;
        self.apply_playback_loop();
        if let Some(item_id) = self.active_item_id {
            cx.emit(MpvPreviewEvent::LoopPlaybackChanged {
                item_id,
                loop_playback: self.loop_enabled,
            });
        }
        cx.notify();
    }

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

    /// Sets the loop flag of the next loaded clip (Swift `VideoItem.loopPlayback`). Call before
    /// [`Self::load_item_at`].
    pub fn set_loop_playback(&mut self, loop_playback: bool) {
        self.loop_enabled = loop_playback;
    }

    /// Applies a loop change made elsewhere (the fullscreen player) to the loaded clip.
    pub fn sync_loop_playback(
        &mut self,
        item_id: QueueItemId,
        loop_playback: bool,
        cx: &mut Context<Self>,
    ) {
        if self.active_item_id != Some(item_id) || self.loop_enabled == loop_playback {
            return;
        }
        self.loop_enabled = loop_playback;
        self.apply_playback_loop();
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

    /// Frame-grid trim rules for the loaded clip (a 0.01 s grid for audio-only media).
    fn trim_editor(&self) -> TrimEditor {
        TrimEditor::with_frame_rate(self.known_duration().unwrap_or(0.0), self.trim_fps)
    }

    /// mpv's duration, or the probed one while mpv is still loading; `None` when neither is known.
    fn known_duration(&self) -> Option<f64> {
        [self.state.duration, self.metadata_duration]
            .into_iter()
            .find(|d| d.is_finite() && *d > 0.0)
    }

    /// Crop geometry in display units for the loaded clip (DAR-aware, rotation included).
    fn crop_editor(&self) -> CropEditor {
        let (w, h) = self.source_dimensions.unwrap_or((1920, 1080));
        let dar = self
            .display_aspect_ratio
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or((w.max(1) as f64) / (h.max(1) as f64));
        CropEditor::new(dar)
    }

    /// Ratio the crop box is locked to (`None` for Free).
    fn crop_lock_ratio(&self) -> Option<f64> {
        self.crop_aspect.and_then(CropAspectPreset::ratio)
    }

    /// Edits the crop starting from the current box (or the full frame) and stores it with the
    /// chosen aspect lock; a box that ends up full-frame clears the crop (Swift `updateCrop`).
    fn update_crop(
        &mut self,
        change: impl FnOnce(&CropEditor, &CropRect) -> CropRect,
        cx: &mut Context<Self>,
    ) {
        let Some(item_id) = self.active_item_id.filter(|_| self.has_video) else {
            return;
        };
        let editor = self.crop_editor();
        let current = self.crop.clone().unwrap_or_else(CropRect::full_frame);
        let mut next = change(&editor, &current);
        next.preset = self.crop_aspect;
        let next = (!next.is_full_frame()).then_some(next);
        self.crop = next.clone();
        cx.emit(MpvPreviewEvent::CropChanged {
            item_id,
            crop: next,
        });
        cx.notify();
    }

    /// Locks the crop to `aspect` (`None` unlocks) and reshapes the box to match it.
    fn select_crop_aspect(&mut self, aspect: Option<CropAspectPreset>, cx: &mut Context<Self>) {
        self.crop_aspect = aspect;
        let ratio = aspect.and_then(CropAspectPreset::ratio);
        self.update_crop(
            |editor, rect| match ratio {
                Some(r) => editor.fitted(rect, r),
                None => rect.clone(),
            },
            cx,
        );
    }

    /// Resets the crop to the full frame and unlocks the aspect ratio.
    fn reset_crop(&mut self, cx: &mut Context<Self>) {
        self.crop_aspect = None;
        if let Some(item_id) = self.active_item_id {
            self.crop = None;
            cx.emit(MpvPreviewEvent::CropChanged {
                item_id,
                crop: None,
            });
        }
        cx.notify();
    }

    /// Scales the crop box around its center, keeping a locked aspect ratio.
    fn scale_crop(&mut self, factor: f64, cx: &mut Context<Self>) {
        let lock = self.crop_lock_ratio();
        self.update_crop(|editor, rect| editor.scaled(rect, factor, lock), cx);
    }

    /// Moves the crop box by a normalized delta.
    fn move_crop(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        self.update_crop(|editor, rect| editor.moved(rect, dx, dy), cx);
    }

    /// Centers the crop box; with no crop yet, starts from an 80% box in the chosen ratio.
    fn center_crop(&mut self, cx: &mut Context<Self>) {
        let lock = self.crop_lock_ratio();
        self.update_crop(
            |editor, rect| {
                let mut r = rect.clone();
                if r.is_full_frame() {
                    let start = lock.map(|ratio| editor.fitted(&r, ratio)).unwrap_or(r);
                    r = editor.scaled(&start, 0.8, lock);
                }
                editor.centered(&r)
            },
            cx,
        );
    }

    /// Pixel grid the crop fields edit, oriented as the preview shows it.
    fn crop_pixel_frame(&self) -> (u32, u32) {
        let (w, h) = self.source_dimensions.unwrap_or((1920, 1080));
        (w.max(1), h.max(1))
    }

    /// Current crop (or full frame) in whole pixels: `[x, y, width, height]`.
    fn crop_pixel_rect(&self) -> [i64; 4] {
        let (w, h) = self.crop_pixel_frame();
        let r = self.crop.clone().unwrap_or_else(CropRect::full_frame);
        [
            (r.x * w as f64).round() as i64,
            (r.y * h as f64).round() as i64,
            (r.width * w as f64).round() as i64,
            (r.height * h as f64).round() as i64,
        ]
    }

    /// Writes the current crop into the X/Y/W/H fields when it changed since the last write.
    fn sync_crop_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.crop_pixel_rect();
        if self.crop_input_values == Some(values) {
            return;
        }
        self.crop_input_values = Some(values);
        for (input, value) in self.crop_inputs.iter().zip(values) {
            input.update(cx, |state, cx| state.set_value(value.to_string(), window, cx));
        }
    }

    /// Applies the typed pixel values. Values are clamped to the frame; with an aspect-ratio
    /// lock, the edited dimension wins and the other follows (Swift `applyPixelInputs`).
    fn apply_crop_pixel_inputs(&mut self, edited_field: usize, cx: &mut Context<Self>) {
        let typed: Vec<Option<i64>> = self
            .crop_inputs
            .iter()
            .map(|input| input.read(cx).value().trim().parse::<i64>().ok())
            .collect();
        let current = self.crop_pixel_rect();
        let (Some(x), Some(y), Some(w), Some(h)) = (typed[0], typed[1], typed[2], typed[3]) else {
            // Invalid text: show the applied values again.
            self.crop_input_values = None;
            cx.notify();
            return;
        };
        if [x, y, w, h] == current {
            return;
        }
        let (fw, fh) = self.crop_pixel_frame();
        let lock = self.crop_lock_ratio();
        let typed_rect = CropRect {
            x: x as f64 / fw as f64,
            y: y as f64 / fh as f64,
            width: w as f64 / fw as f64,
            height: h as f64 / fh as f64,
            preset: None,
        };
        self.update_crop(
            move |editor, rect| {
                let mut next = editor.clamped(&typed_rect);
                if let Some(ratio) = lock {
                    if edited_field >= 2 {
                        next = editor.matching(&next, ratio, edited_field == 2);
                    } else {
                        // Only the position changed; keep the locked size.
                        next.width = rect.width;
                        next.height = rect.height;
                        next = editor.clamped(&next);
                    }
                }
                next
            },
            cx,
        );
        // Show the values actually applied (clamped or ratio-adjusted).
        self.crop_input_values = None;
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
        self.crop_shift_ratio = None;
        if self.crop_drag.take().is_some()
            && let Some(item_id) = self.active_item_id
        {
            let crop = self.crop.clone().filter(|c| !c.is_full_frame()).map(|mut c| {
                c.preset = self.crop_aspect;
                c
            });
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
        self.cancel_waveform_decode();
        self.filmstrip_pending = false;
        self.keyframes = KeyframeIndex::default();
        self.audio_meter = None;
        self.audio_spectrum = None;
        self.session_lufs = None;
        self.trim = TrimPlan::default();
        self.crop = None;
        self.crop_aspect = None;
        self.crop_editing = false;
        self.show_more_controls = false;
        self.open_track_menu = None;
        self.state = MpvState::default();
        self.audio_track_count = 0;
        self.audio_track_labels.clear();
        self.audio_track_channels.clear();
        self.audio_track_layouts.clear();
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
        let editor = self.trim_editor();
        let (start, end) = editor.setting_in(editor.snap(self.state.position), self.trim.end);
        self.apply_trim(item_id, TrimPlan { start, end }, cx);
    }

    fn set_trim_out(&mut self, cx: &mut Context<Self>) {
        let Some(item_id) = self.active_item_id else {
            return;
        };
        let editor = self.trim_editor();
        let (start, end) = editor.setting_out(editor.snap(self.state.position), self.trim.start);
        self.apply_trim(item_id, TrimPlan { start, end }, cx);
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
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                trim.start,
                trim.end,
                self.known_duration(),
            );
        }
        cx.emit(MpvPreviewEvent::TrimChanged { item_id, trim });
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
            let _ = guard.set_playback_loop(
                self.loop_enabled,
                snapped.start,
                snapped.end,
                self.known_duration(),
            );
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

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The crop pixel fields own typed text, selection and cursor keys while focused.
        if self
            .crop_inputs
            .iter()
            .any(|input| input.focus_handle(cx).is_focused(window))
        {
            return;
        }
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
                        self.timecode_mode.setting(),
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

        let key = event.keystroke.key.as_str();
        // Crop commands act only while the crop tool is open (Swift `PreviewPlayerView.perform`).
        let resolved = self
            .shortcuts
            .resolve(ShortcutScope::Preview, key, primary, alt, shift)
            .filter(|cmd| !is_crop_tool_command(*cmd) || (self.crop_editing && self.has_video))
            // Audio-only clips have no crop tool or still capture (Swift hides and disables them).
            .filter(|cmd| {
                self.has_video
                    || !matches!(
                        cmd,
                        ShortcutCommand::PreviewToggleCropMode | ShortcutCommand::PreviewScreenshot
                    )
            });
        // Shift+←/→ step 10 frames (a Rust addition kept from earlier releases).
        if resolved.is_none() && shift && !primary && !alt {
            let nk = amc_core::normalize_key(key);
            if nk == "left" || nk == "right" {
                let step = 10.0 / self.source_fps.max(1.0);
                if nk == "left" {
                    self.seek_absolute((self.state.position - step).max(0.0), cx);
                } else {
                    let dur = self.state.duration.max(0.0);
                    self.seek_absolute((self.state.position + step).min(dur), cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        // Arrows and Space with modifiers that do nothing here run what the bare key runs.
        let resolved = resolved.or_else(|| {
            self.shortcuts
                .resolve_bare_key_fallback(ShortcutScope::Preview, key, primary, alt, shift)
        });
        if let Some(cmd) = resolved {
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
                // K toggles play/pause like Swift's trim view (pauses a shuttle, resumes at 1×).
                ShortcutCommand::PreviewShuttlePause => {
                    self.shuttle_jkl(if self.state.paused { 1 } else { 0 }, cx)
                }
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
                    // Swift `PreviewPlayerView.perform(.trimToggleCrop)`: only opens or closes the
                    // crop controls; the frame stays uncropped until the box is edited.
                    self.crop_editing = !self.crop_editing;
                    cx.notify();
                }
                ShortcutCommand::PreviewResetCrop => self.reset_crop(cx),
                ShortcutCommand::PreviewCropFree => self.select_crop_aspect(None, cx),
                ShortcutCommand::PreviewCrop21x9 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio21x9), cx)
                }
                ShortcutCommand::PreviewCrop16x9 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio16x9), cx)
                }
                ShortcutCommand::PreviewCrop3x2 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio3x2), cx)
                }
                ShortcutCommand::PreviewCrop4x3 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio4x3), cx)
                }
                ShortcutCommand::PreviewCrop1x1 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio1x1), cx)
                }
                ShortcutCommand::PreviewCrop3x4 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio3x4), cx)
                }
                ShortcutCommand::PreviewCrop2x3 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio2x3), cx)
                }
                ShortcutCommand::PreviewCrop9x16 => {
                    self.select_crop_aspect(Some(CropAspectPreset::Ratio9x16), cx)
                }
                ShortcutCommand::PreviewCropLarger => self.scale_crop(1.05, cx),
                ShortcutCommand::PreviewCropSmaller => self.scale_crop(0.95, cx),
                ShortcutCommand::PreviewMoveCropLeft => self.move_crop(-0.01, 0.0, cx),
                ShortcutCommand::PreviewMoveCropRight => self.move_crop(0.01, 0.0, cx),
                ShortcutCommand::PreviewMoveCropUp => self.move_crop(0.0, -0.01, cx),
                ShortcutCommand::PreviewMoveCropDown => self.move_crop(0.0, 0.01, cx),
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
                ShortcutCommand::PreviewToggleAudioMeter => {
                    self.show_audio_meter = !self.show_audio_meter;
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        if primary || alt {
            return;
        }
        match amc_core::normalize_key(key).as_str() {
            "home" => self.seek_absolute(self.trim.start.unwrap_or(0.0), cx),
            "end" => {
                let target = self.trim.end.unwrap_or(self.state.duration);
                self.seek_absolute(target, cx);
            }
            _ => {
                // Number keys, +, -, ., : and ; start timecode entry (Swift `handleKeyCommand`).
                if let Some(ch) = event.keystroke.key_char.as_deref()
                    && ch.len() == 1
                    && ch
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ':' | ';'))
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
                    let peak_changed = view.audio_meter.as_ref().is_some_and(|meter| {
                        crate::player_core::update_peak_hold_bars(
                            &mut view.peak_hold_db,
                            meter,
                            view.state.paused,
                            view.state.position,
                        )
                    });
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

    /// Opens the crop controls without changing the crop (Swift `PreviewPlayerView` opens them in
    /// Free mode with a full-frame box; nothing is cropped until the box is edited).
    pub fn enter_crop_mode(&mut self, cx: &mut Context<Self>) {
        // Audio-only clips have no crop tool, and nothing would show to close it again.
        if !self.has_video {
            return;
        }
        self.crop_editing = true;
        cx.notify();
    }

    /// Renders the interactive visual crop overlay box positioned accurately inside the letterboxed viewport.
    fn render_crop_overlay(
        &self,
        viewport_w: f32,
        viewport_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.has_video {
            return None;
        }
        // While editing, an uncropped frame shows a full-frame box whose handles start a crop.
        let full_frame = CropRect::full_frame();
        let crop = match self.crop.as_ref() {
            Some(c) if !c.is_full_frame() => c,
            _ if self.crop_editing => &full_frame,
            _ => return None,
        };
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
        let corner_handle = |mode: CropHandle, cx: &mut Context<Self>| {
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
                        let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                        this.crop_drag = Some((mode, ev.position, c));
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
                                    let c = this.crop.clone().unwrap_or_else(CropRect::full_frame);
                                    this.crop_drag = Some((CropHandle::Move, ev.position, c));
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
                                    .child(corner_handle(CropHandle::TopLeft, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-5.0))
                                    .right(px(-5.0))
                                    .child(corner_handle(CropHandle::TopRight, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-5.0))
                                    .left(px(-5.0))
                                    .child(corner_handle(CropHandle::BottomLeft, cx)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(-5.0))
                                    .right(px(-5.0))
                                    .child(corner_handle(CropHandle::BottomRight, cx)),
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
                                            this.crop_drag = Some((CropHandle::Top, ev.position, c));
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
                                            this.crop_drag = Some((CropHandle::Bottom, ev.position, c));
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
                                            this.crop_drag = Some((CropHandle::Left, ev.position, c));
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
                                            this.crop_drag = Some((CropHandle::Right, ev.position, c));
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

        let has_crop = self.crop.as_ref().is_some_and(|c| !c.is_full_frame());
        // Swift shows the crop controls only while the crop tool is open.
        let show_crop_panel = self.crop_editing && self.has_video;
        if show_crop_panel {
            self.sync_crop_inputs(window, cx);
        }
        // Swift minimizes the trim timeline while the crop controls are open.
        let compact_timeline = self.compact_timeline || show_crop_panel;
        let (filmstrip_h, waveform_h) =
            timeline_sections(self.has_video, self.timeline_layer, compact_timeline);
        let timeline_h = if compact_timeline {
            TIMELINE_COMPACT_H
        } else {
            filmstrip_h + waveform_h
        };
        let viewport_h = if show_crop_panel || self.show_more_controls {
            348.0_f32
        } else {
            408.0_f32
        } - (timeline_h - TIMELINE_LEGACY_H).max(0.0);
        // One lane per channel in the waveform image, labelled like Swift, with yellow caps
        // where an export volume would clip.
        let wave_lane_names = match (&self.waveform, self.active_audio_stream_and_channels()) {
            (Some(envelopes), Some(_)) if waveform_h > 0.0 => {
                self.waveform_lane_names(envelopes.len() as u32)
            }
            _ => Vec::new(),
        };
        let wave_paint = self.waveform.clone().map(|envelopes| WaveformPaintInput {
            envelopes,
            duration: self.known_duration().unwrap_or(0.0),
            gain: f64::from(self.waveform_gain_scale()),
            scale: WaveformAmplitudeScale::from_log(self.waveform_log_scale),
            marks_clipping: self.volume_line().applies_to_export,
        });
        // Swift `decodeProgressOverlay`: the part still decoding, while the waveform draws in.
        let wave_decoded_fraction = self
            .waveform
            .as_ref()
            .filter(|_| self.waveform_partial)
            .zip(self.known_duration())
            .map(|(envelopes, duration)| {
                let decoded = envelopes.first().map_or(0.0, WaveformEnvelope::duration);
                (decoded / duration).clamp(0.0, 1.0) as f32
            })
            .filter(|fraction| *fraction < 0.98);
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
        let waveform_bounds_paint = self.waveform_bounds.clone();
        let waveform_bounds_drag = self.waveform_bounds.clone();

        // In / Out jump buttons show the trim points in the current timecode mode (Swift
        // `PreviewTrimControls.controlButtons`).
        let trim_in_secs = self.trim.start.unwrap_or(0.0);
        let trim_out_secs = self.trim.end.unwrap_or(dur);
        let format_tc = |secs: f64| {
            self.timecode_mode.format_position_with_source(
                secs,
                self.source_fps,
                self.source_timecode.as_deref(),
            )
        };
        let trim_in_tc = format_tc(trim_in_secs);
        let trim_out_tc = format_tc(trim_out_secs);
        let trim_length = has_trim.then(|| format_duration((trim_out_secs - trim_in_secs).max(0.0)));
        let tc_jump_tip = format!(
            "Jump to timecode ({}) — e.g. 5.1, +10, ..15, 01:00:05:00",
            self.shortcuts
                .binding_for(ShortcutCommand::PreviewJumpTimecode)
                .display_label()
        );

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
                                let editor = this.crop_editor();
                                // A locked ratio wins; on a free box, Shift keeps the ratio the
                                // box had when Shift was first held (Swift `CropOverlayView`).
                                let lock = this.crop_lock_ratio().or_else(|| {
                                    if ev.modifiers.shift {
                                        Some(*this.crop_shift_ratio.get_or_insert_with(|| {
                                            editor.display_aspect_ratio_of(&start_crop)
                                        }))
                                    } else {
                                        this.crop_shift_ratio = None;
                                        None
                                    }
                                });
                                let updated = editor.resized(
                                    &start_crop,
                                    mode,
                                    dx,
                                    dy,
                                    ev.modifiers.alt,
                                    lock,
                                );
                                this.crop_alt_active = ev.modifiers.alt && mode != CropHandle::Move;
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
                                    || !self.has_video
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
                            .when(self.has_alpha && self.has_video && self.current_frame.is_some(), |el| {
                                el.child(
                                    img(alpha_checkerboard_image())
                                        .absolute()
                                        .inset_0()
                                        .size_full()
                                        .object_fit(ObjectFit::Cover),
                                )
                            })
                            .when_some(self.current_frame.clone().filter(|_| self.has_video), |el, frame| {
                                el.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                            })
                            // Audio-only clips play over a black viewport (Swift `playbackBackground`).
                            .when(!self.has_video && self.loaded_file.is_some(), |el| {
                                el.child(div().absolute().inset_0().bg(rgb(0x000000)))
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
                                    || (!self.native_metal && self.has_video && self.current_frame.is_none())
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
                                                "5.1, +10, or ..15 (Enter)".to_string()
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
                                                    tc_jump_tip.clone(),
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
                                            "5.1, +10, or ..15 (Enter)".to_string()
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
                                                tc_jump_tip.clone(),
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
                    .h(px(timeline_h))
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
                                        anchor_secs: this.trim_editor().snap(anchor),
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
                                this.finish_volume_line_drag(cx);
                                return;
                            }
                            let bounds = waveform_bounds_drag.get();
                            let h = f32::from(bounds.size.height).max(1.0);
                            let rel_y =
                                (f32::from(ev.position.y) - f32::from(bounds.origin.y)).clamp(0.0, h);
                            this.drag_volume_line((rel_y / h) as f64, cx);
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
                            this.finish_volume_line_drag(cx);
                            this.finish_timeline_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.finish_volume_line_drag(cx);
                            this.finish_timeline_drag(cx);
                        }),
                    )
                    // Filmstrip stacked above the waveform (Swift `TrimTimelineView`); the
                    // waveform spans the whole height for audio-only clips and while cropping.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .flex_col()
                            .when(filmstrip_h > 0.0, |col| {
                                col.child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .h(px(filmstrip_h))
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .when(waveform_h > 0.0, |strip| {
                                            strip
                                                .border_b(design::HAIRLINE)
                                                .border_color(design::ring::SUBTLE)
                                        })
                                        // Swift tints thumbnail slots orange while they generate.
                                        .when(self.filmstrip.is_none() && self.filmstrip_pending, |strip| {
                                            strip.bg(rgba(0xf59e0b26))
                                        })
                                        .when_some(self.filmstrip.clone(), |strip, image| {
                                            strip.child(img(image).size_full().object_fit(ObjectFit::Fill))
                                        })
                                        .when(self.filmstrip.is_none() && !self.filmstrip_pending, |strip| {
                                            strip.child(timeline_placeholder("No thumbnails", theme_muted))
                                        }),
                                )
                            })
                            .when(waveform_h > 0.0, |col| {
                                let wave_text = self.waveform.is_none().then_some(if self.waveform_pending {
                                    "Generating waveform…"
                                } else {
                                    "Waveform unavailable"
                                });
                                col.child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .h(px(waveform_h))
                                        .flex_shrink_0()
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    waveform_bounds_paint.set(bounds);
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                        .when_some(wave_paint, |wave_el, paint| {
                                            let paint_cache = self.waveform_paint_cache.clone();
                                            wave_el
                                                .child(
                                                    canvas(
                                                        |_, _, _| {},
                                                        move |bounds, _, window, _| {
                                                            paint_waveform(&paint, &paint_cache, bounds, window);
                                                        },
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .when_some(wave_decoded_fraction, |el, decoded| {
                                                    el.child(
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .right_0()
                                                            .left(relative(decoded))
                                                            .bg(rgba(0xffffff0d))
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .child(Spinner::new().xsmall()),
                                                    )
                                                })
                                                .children({
                                                    let lanes = wave_lane_names.len().max(1) as f32;
                                                    let mono = theme_mono.clone();
                                                    wave_lane_names.iter().enumerate().map(move |(lane, name)| {
                                                        // Clear of the 10 px In handle at the left edge.
                                                        div()
                                                            .absolute()
                                                            .left(px(14.0))
                                                            .top(relative(lane as f32 / lanes))
                                                            .mt(px(2.0))
                                                            .text_size(px(9.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .font_family(mono.clone())
                                                            .text_color(rgb(0x808080))
                                                            .child(name.clone())
                                                    }).collect::<Vec<_>>()
                                                })
                                                // Volume line (Swift `VolumeLineLayer`): solid while it sets the export
                                                // volume, dashed while it only enlarges the waveform, dimmed while
                                                // loudness normalization applies. Drag in 0.5 dB steps; double-click
                                                // resets it.
                                            .child({
                                                let line = self.volume_line();
                                                let top_frac = VolumeLine::fraction(line.decibels) as f32;
                                                let color = if line.applies_to_export && line.enabled {
                                                    rgba(0xffffffff)
                                                } else {
                                                    rgba(0xffffff8c)
                                                };
                                                let stroke = div()
                                                    .w_full()
                                                    .h_0()
                                                    .border_t(px(if self.gain_dragging { 2.0 } else { 1.0 }))
                                                    .border_color(color);
                                                let stroke = if line.applies_to_export {
                                                    stroke
                                                } else {
                                                    stroke.border_dashed()
                                                };
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .child(
                                                        div()
                                                            .id("mpv-gain-line-drag")
                                                            .absolute()
                                                            .left_0()
                                                            .right_0()
                                                            .top(relative(top_frac))
                                                            .mt(px(-5.0))
                                                            .h(px(10.0))
                                                            .flex()
                                                            .items_center()
                                                            .when(line.enabled, |band| {
                                                                band.cursor_ns_resize().on_mouse_down(
                                                                    MouseButton::Left,
                                                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                                                        cx.stop_propagation();
                                                                        if ev.click_count >= 2 {
                                                                            let line = this.volume_line();
                                                                            this.gain_dragging = false;
                                                                            this.drag_volume_line(
                                                                                VolumeLine::fraction(line.reset_decibels()),
                                                                                cx,
                                                                            );
                                                                            this.commit_volume_line(cx);
                                                                        } else {
                                                                            this.gain_dragging = true;
                                                                        }
                                                                        cx.notify();
                                                                    }),
                                                                )
                                                            })
                                                            .child(stroke),
                                                    )
                                                    .child(
                                                        div()
                                                            .absolute()
                                                            .right(px(10.0))
                                                            .top(relative(top_frac.clamp(0.0, 1.0)))
                                                            .mt(px(-7.0))
                                                            .px(px(4.0))
                                                            .rounded(px(7.0))
                                                            .bg(color)
                                                            .text_size(px(9.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(0x000000))
                                                            .child(line.label()),
                                                    )
                                            })
                                        })
                                        .when_some(wave_text, |wave_el, text| {
                                            wave_el.child(timeline_placeholder(text, theme_muted))
                                        }),
                                )
                            }),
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
                                            this.begin_timeline_drag(
                                                TimelineDragMode::SymmetricTrim {
                                                    orig_start: this.trim.start.unwrap_or(0.0),
                                                    orig_end: this.trim.end.unwrap_or(dur),
                                                    from_start: true,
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
                                            this.begin_timeline_drag(
                                                TimelineDragMode::SymmetricTrim {
                                                    orig_start: this.trim.start.unwrap_or(0.0),
                                                    orig_end: this.trim.end.unwrap_or(dur),
                                                    from_start: false,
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
                let key_hint = |cmd: ShortcutCommand| self.shortcuts.binding_for(cmd).display_label();
                let icon_btn = |id: &'static str, active: bool, tip: SharedString| {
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
                                icon_btn("mpv-back-1f", false, format!("Step back 1 frame ({})", key_hint(ShortcutCommand::PreviewStepBack)).into())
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
                                icon_btn("mpv-fwd-1f", false, format!("Step forward 1 frame ({})", key_hint(ShortcutCommand::PreviewStepForward)).into())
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
                                icon_btn("trim-set-in", self.trim.start.is_some(), format!("Set Trim In ({})", key_hint(ShortcutCommand::PreviewSetIn)).into())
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
                                icon_btn("trim-set-out", self.trim.end.is_some(), format!("Set Trim Out ({})", key_hint(ShortcutCommand::PreviewSetOut)).into())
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
                                        format!("Clear trim points ({})", key_hint(ShortcutCommand::PreviewClearTrim)).into(),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_trim(cx);
                                    }))
                                    .child(icon(AmcIcon::Close, 13.0, rgb(0xa1a1aa))),
                                )
                            })
                            .child(
                                div()
                                    .id("trim-jump-in")
                                    .ml_1()
                                    .px_1()
                                    .rounded(design::radius::XS)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_family(theme_mono.clone())
                                    .text_color(rgb(0x38bdf8))
                                    .tooltip(design::tooltip(format!(
                                        "Jump to trim start ({})",
                                        key_hint(ShortcutCommand::PreviewJumpToIn)
                                    )))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_absolute(trim_in_secs, cx);
                                    }))
                                    .child(format!("⇤ {trim_in_tc}")),
                            )
                            .child(
                                div()
                                    .id("trim-jump-out")
                                    .px_1()
                                    .rounded(design::radius::XS)
                                    .hover(|s| s.bg(design::surface::CAPSULE_HOVER))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_family(theme_mono.clone())
                                    .text_color(rgb(0x38bdf8))
                                    .tooltip(design::tooltip(format!(
                                        "Jump to trim end ({})",
                                        key_hint(ShortcutCommand::PreviewJumpToOut)
                                    )))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_absolute(trim_out_secs, cx);
                                    }))
                                    .child(format!("{trim_out_tc} ⇥")),
                            )
                            .when_some(trim_length, |el, length| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .font_family(theme_mono.clone())
                                        .text_color(rgb(0xfbbf24))
                                        .child(format!("({length})")),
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
                            .when(self.has_video, |el| el.child(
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
                                    .tooltip(design::tooltip(format!(
                                        "Toggle crop controls ({})",
                                        key_hint(ShortcutCommand::PreviewToggleCropMode)
                                    )))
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
                            ))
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
                                    format!("Loop playback ({})", key_hint(ShortcutCommand::PreviewToggleLoop)).into(),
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
                                        format!("Show / hide audio level meter ({})", key_hint(ShortcutCommand::PreviewToggleAudioMeter)).into(),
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
                                        if self.has_video {
                                            format!("Capture full-resolution still frame ({})", key_hint(ShortcutCommand::PreviewScreenshot)).into()
                                        } else {
                                            "Screenshot capture is unavailable for audio-only clips".into()
                                        },
                                    )
                                    .when(!self.has_video, |b| b.opacity(0.4).cursor_default())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.has_video {
                                            return;
                                        }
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
                                            "Reveal last captured still frame in file manager".into(),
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
                                        format!("Open Fullscreen Player ({})", key_hint(ShortcutCommand::PreviewToggleFullscreen)).into(),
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
                                    "More tools: keyframes, waveform display, gain, volume & chapters".into(),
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
            // Waveform controls under the timeline (Swift `PreviewTrimControls.waveformControls`).
            .when(self.waveform.is_some() && !show_crop_panel, |el| {
                let export_on = self.apply_gain_to_export;
                let export_blocked = !export_on && self.loudness_active;
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Checkbox::new("trim-volume-to-export")
                                .small()
                                .label("Apply volume to export")
                                .checked(export_on)
                                .disabled(export_blocked)
                                .tooltip(if self.loudness_active {
                                    "Loudness normalization sets this item's export level, so a volume change would have no effect. Turn it off for this item under Adjustments to use the volume line."
                                } else {
                                    "When on, dragging the line over the waveform changes this item's export volume, and playback follows it. When off, the line only enlarges the waveform. Double-click the line to reset it."
                                })
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.set_volume_applies_to_export(*checked, cx);
                                })),
                        )
                        .child(
                            Checkbox::new("trim-waveform-log-scale")
                                .small()
                                .label("Log scale")
                                .checked(self.waveform_log_scale)
                                .tooltip("Show the waveform in decibels, so quiet passages stay visible. Playback and export are unchanged.")
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.waveform_log_scale = *checked;
                                    cx.emit(MpvPreviewEvent::WaveformLogScaleChanged(*checked));
                                    cx.notify();
                                })),
                        ),
                )
            })
            // Crop controls (Swift `CropControlsView`): aspect ratio, X/Y/W/H pixel fields,
            // Reset / Center / Done, and the output size with the re-encode note.
            .when(show_crop_panel, |el| {
                let (frame_w, frame_h) = self.crop_pixel_frame();
                let output_label = self.crop.as_ref().filter(|c| !c.is_full_frame()).map(|c| {
                    let (ow, oh, square) =
                        crop_output_size(c, frame_w, frame_h, self.display_aspect_ratio);
                    if square {
                        format!("Output {ow} × {oh} (square pixels)")
                    } else {
                        format!("Output {ow} × {oh}")
                    }
                });
                let aspect_button = |id: SharedString,
                                     label: &'static str,
                                     tip: &'static str,
                                     aspect: Option<CropAspectPreset>,
                                     active: bool,
                                     cx: &mut Context<Self>| {
                    let btn = Button::new(id).xsmall().label(label).tooltip(tip);
                    let btn = if active { btn.primary() } else { btn.ghost() };
                    btn.on_click(cx.listener(move |this, _, _, cx| {
                        this.select_crop_aspect(aspect, cx);
                    }))
                };
                let pixel_field = |label: &'static str, input: &Entity<InputState>| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w(px(10.0))
                                .text_xs()
                                .text_color(theme_muted)
                                .child(label),
                        )
                        .child(div().w(px(56.0)).child(Input::new(input).xsmall()))
                };
                el.child(
                    div()
                        .w_full()
                        .px_2p5()
                        .py_2()
                        .rounded(design::radius::MD)
                        .bg(design::surface::SUBSURFACE)
                        .border(design::HAIRLINE)
                        .border_color(design::chip::AMBER.border)
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1()
                                .child(aspect_button(
                                    "crop-aspect-free".into(),
                                    "Free",
                                    "Free aspect ratio",
                                    None,
                                    self.crop_aspect.is_none(),
                                    cx,
                                ))
                                .children(CropAspectPreset::ALL.iter().copied().map(|aspect| {
                                    aspect_button(
                                        SharedString::from(format!("crop-aspect-{aspect:?}")),
                                        aspect.label(),
                                        aspect.display_name(),
                                        Some(aspect),
                                        self.crop_aspect == Some(aspect),
                                        cx,
                                    )
                                }))
                                .child(
                                    div()
                                        .mx_1()
                                        .h(px(16.0))
                                        .w(px(1.0))
                                        .bg(design::ring::DEFAULT),
                                )
                                .child(pixel_field("X", &self.crop_inputs[0]))
                                .child(pixel_field("Y", &self.crop_inputs[1]))
                                .child(pixel_field("W", &self.crop_inputs[2]))
                                .child(pixel_field("H", &self.crop_inputs[3]))
                                .child(
                                    div()
                                        .mx_1()
                                        .h(px(16.0))
                                        .w(px(1.0))
                                        .bg(design::ring::DEFAULT),
                                )
                                .child(
                                    Button::new("crop-reset-btn")
                                        .ghost()
                                        .xsmall()
                                        .label("Reset")
                                        .tooltip("Reset crop")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_crop(cx);
                                        })),
                                )
                                .child(
                                    Button::new("crop-center")
                                        .ghost()
                                        .xsmall()
                                        .label("Center")
                                        .tooltip("Center the crop box in the frame")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.center_crop(cx);
                                        })),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("crop-done-btn")
                                        .primary()
                                        .xsmall()
                                        .label("Done")
                                        .tooltip("Exit crop mode")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.crop_editing = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1()
                                .text_xs()
                                .text_color(theme_muted)
                                .child(icon(AmcIcon::Info, 11.0, theme_muted))
                                .when_some(output_label, |row, label| {
                                    row.child(
                                        div()
                                            .font_family(theme_mono.clone())
                                            .child(label),
                                    )
                                    .child("·")
                                })
                                .child(
                                    div()
                                        .when(self.is_stream_copy && has_crop, |d| {
                                            d.text_color(rgb(0xfcd34d))
                                        })
                                        .child(
                                            "Note: Crop requires re-encoding and will not work with Stream Copy preset.",
                                        ),
                                ),
                        ),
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
                        .when(self.apply_gain_to_export && !self.loudness_active, |row| {
                            row.child(
                                Button::new("mpv-gain-dec")
                                    .ghost()
                                    .xsmall()
                                    .label("−1dB")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_gain_db =
                                            (this.export_gain_db - 1.0).clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB);
                                        this.sync_mpv_export_gain();
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: this.export_gain_db,
                                                enabled: true,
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
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: 0.0,
                                                enabled: true,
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
                                            (this.export_gain_db + 1.0).clamp(EXPORT_GAIN_MIN_DB, EXPORT_GAIN_MAX_DB);
                                        this.sync_mpv_export_gain();
                                        if let Some(id) = this.active_item_id {
                                            cx.emit(MpvPreviewEvent::ExportGainChanged {
                                                item_id: id,
                                                gain_db: this.export_gain_db,
                                                enabled: true,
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
                                        IMAGE_SEQUENCE_FRAME_RATES
                                            .into_iter()
                                            .map(|fps| {
                                                let active = (cur_fps - fps).abs() < 0.01;
                                                let lbl = if (fps - fps.round()).abs() < 0.001 {
                                                    format!("{:.0}", fps)
                                                } else {
                                                    format!("{fps:.3}").trim_end_matches('0').to_string()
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
            crate::player_core::dispose_player_async(player);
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
        use amc_media::MpvFrame;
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
    fn trim_drags_snap_to_frames_through_the_trim_editor() {
        let editor = TrimEditor::with_frame_rate(10.0, Some(25.0));
        let close = |got: Option<f64>, want: f64| {
            let got = got.expect("expected a stored point");
            assert!((got - want).abs() < 1e-9, "got {got}, want {want}");
        };
        let untrimmed = TrimPlan::default();

        // Handles snap to the grid and stop one frame from the other point.
        let (trim, seek) =
            trim_drag_update(TimelineDragMode::TrimIn, 2.013, &untrimmed, &editor).unwrap();
        close(trim.start, 2.0);
        assert_eq!(trim.end, None);
        assert!((seek - 2.0).abs() < 1e-9);
        let bounded = TrimPlan {
            start: Some(2.0),
            end: Some(5.0),
        };
        let (trim, _) =
            trim_drag_update(TimelineDragMode::TrimOut, 1.0, &bounded, &editor).unwrap();
        close(trim.start, 2.0);
        close(trim.end, 2.04);
        // Within half a frame of either end counts as untrimmed.
        let (trim, _) =
            trim_drag_update(TimelineDragMode::TrimIn, 0.015, &bounded, &editor).unwrap();
        assert_eq!(trim.start, None);
        let (trim, _) =
            trim_drag_update(TimelineDragMode::TrimOut, 9.99, &bounded, &editor).unwrap();
        assert_eq!(trim.end, None);

        // Painting a range works right to left and keeps at least one frame.
        let paint = TimelineDragMode::PaintRange { anchor_secs: 6.0 };
        let (trim, _) = trim_drag_update(paint, 3.987, &bounded, &editor).unwrap();
        close(trim.start, 4.0);
        close(trim.end, 6.0);
        let (trim, _) = trim_drag_update(paint, 6.001, &bounded, &editor).unwrap();
        close(trim.start, 6.0);
        close(trim.end, 6.04);

        // Alt-dragging the out handle grows both ends evenly, stopping at the media start.
        let symmetric = TimelineDragMode::SymmetricTrim {
            orig_start: 2.0,
            orig_end: 5.0,
            from_start: false,
        };
        let (trim, seek) = trim_drag_update(symmetric, 8.0, &bounded, &editor).unwrap();
        assert_eq!(trim.start, None);
        close(trim.end, 7.0);
        assert!((seek - 7.0).abs() < 1e-9);

        // Sliding keeps the length.
        let slide = TimelineDragMode::SlideWindow {
            anchor_secs: 3.0,
            orig_start: 2.0,
            orig_end: 5.0,
        };
        let (trim, _) = trim_drag_update(slide, 9.0, &bounded, &editor).unwrap();
        close(trim.start, 7.0);
        assert_eq!(trim.end, None);

        assert!(trim_drag_update(TimelineDragMode::Scrub, 1.0, &bounded, &editor).is_none());
    }

    #[::core::prelude::v1::test]
    fn volume_line_maps_a_fixed_axis_in_half_decibel_steps() {
        assert!((VolumeLine::fraction(24.0) - 0.0).abs() < 1e-9);
        assert!((VolumeLine::fraction(-30.0) - 1.0).abs() < 1e-9);
        assert!((VolumeLine::fraction(0.0) - 24.0 / 54.0).abs() < 1e-9);
        assert!((VolumeLine::fraction(99.0) - 0.0).abs() < 1e-9);

        let export = VolumeLine {
            decibels: 3.5,
            min_db: EXPORT_GAIN_MIN_DB,
            max_db: EXPORT_GAIN_MAX_DB,
            applies_to_export: true,
            enabled: true,
        };
        assert_eq!(export.decibels_at_fraction(VolumeLine::fraction(0.2)), 0.0);
        assert_eq!(export.decibels_at_fraction(VolumeLine::fraction(-7.3)), -7.5);
        assert_eq!(export.decibels_at_fraction(1.2), EXPORT_GAIN_MIN_DB);
        assert_eq!(export.label(), "+3.5 dB");
        assert_eq!(VolumeLine { decibels: -2.0, ..export }.label(), "−2 dB");
        assert_eq!(VolumeLine { decibels: 0.02, ..export }.label(), "0 dB");
        assert_eq!(export.reset_decibels(), 0.0);

        // Display-only enlargement: 0…+24 dB, labelled as a factor.
        let display = VolumeLine {
            decibels: 12.0,
            min_db: 0.0,
            max_db: WAVEFORM_DISPLAY_MAX_DB,
            applies_to_export: false,
            enabled: true,
        };
        assert_eq!(display.decibels_at_fraction(VolumeLine::fraction(-10.0)), 0.0);
        assert_eq!(display.label(), "4×");
        assert_eq!(VolumeLine { decibels: 0.0, ..display }.label(), "1×");
        assert_eq!(VolumeLine { decibels: 3.0, ..display }.label(), "1.4×");
    }

    #[::core::prelude::v1::test]
    fn meter_readings_show_one_decimal_or_minus_infinity() {
        assert_eq!(meter_reading(-12.345), "-12.3");
        assert_eq!(meter_reading(0.0), "0.0");
        assert_eq!(meter_reading(METER_FLOOR_DB), "−∞");
        assert_eq!(meter_reading(f32::NEG_INFINITY), "−∞");
    }

    #[::core::prelude::v1::test]
    fn timeline_stacks_filmstrip_above_waveform_like_swift() {
        use TimelineLayer::*;
        // Video: 72 px filmstrip above a 66 px waveform.
        assert_eq!(timeline_sections(true, Both, false), (72.0, 66.0));
        // Audio-only: the waveform spans the combined 138 px.
        assert_eq!(timeline_sections(false, Both, false), (0.0, 138.0));
        // Rust layer toggle: waveform alone spans the height; the filmstrip alone keeps 72 px,
        // and audio-only clips fall back to the waveform.
        assert_eq!(timeline_sections(true, Waveform, false), (0.0, 138.0));
        assert_eq!(timeline_sections(true, Filmstrip, false), (72.0, 0.0));
        assert_eq!(timeline_sections(false, Filmstrip, false), (0.0, 138.0));
        // Compact mode (and the open crop panel) is only the scrub bar.
        assert_eq!(timeline_sections(true, Both, true), (0.0, 0.0));
    }

    #[::core::prelude::v1::test]
    fn waveform_lanes_use_swift_channel_names() {
        assert_eq!(waveform_channel_names(1, Some("mono")), vec!["Mono"]);
        assert_eq!(waveform_channel_names(2, Some("Stereo")), vec!["Left", "Right"]);
        assert_eq!(
            waveform_channel_names(6, Some("5.1(side)")),
            vec!["Left", "Right", "Center", "LFE", "Side Left", "Side Right"]
        );
        // Unknown layouts, or a layout that disagrees with the channel count, fall back.
        assert_eq!(waveform_channel_names(2, None), vec!["Left", "Right"]);
        assert_eq!(waveform_channel_names(1, Some("stereo")), vec!["Mono"]);
        assert_eq!(
            waveform_channel_names(3, Some("weird")),
            vec!["Channel 1", "Channel 2", "Channel 3"]
        );
    }
}
