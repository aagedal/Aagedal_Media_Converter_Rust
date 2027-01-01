//! Vector waveform painting shared by the trim and stitching timelines (Swift
//! `WaveformEnvelopeView`).

use amc_core::{EnvelopeLayout, WaveformAmplitudeScale, WaveformEnvelope, envelope_columns};
use gpui_kit::*;
use std::cell::RefCell;
use std::sync::Arc;

/// Swift `WaveformEnvelopeView` colours: a pink peak outline, a lighter RMS core and yellow
/// caps where the gained audio would clip.
const WAVE_PEAK_COLOR: u32 = 0xff2e78;
const WAVE_RMS_COLOR: u32 = 0xff9ec2;
const WAVE_CLIP_COLOR: u32 = 0xffd91a;

/// What the trim waveform draws this frame.
pub struct WaveformPaintInput {
    /// One envelope per stacked lane.
    pub envelopes: Arc<Vec<WaveformEnvelope>>,
    /// Source time at the left edge, e.g. a clip's trim start.
    pub source_start: f64,
    /// Seconds the width spans.
    pub duration: f64,
    pub gain: f64,
    pub scale: WaveformAmplitudeScale,
    /// Marks clipping while a volume line sets the export volume.
    pub marks_clipping: bool,
}

struct WaveformLanePaint {
    peak: Option<gpui_kit::Path>,
    rms: Option<gpui_kit::Path>,
    clips: Vec<Bounds<Pixels>>,
}

/// Built waveform paths, reused while the envelopes, bounds, density and scale are unchanged,
/// so playback ticks don't rebuild thousands of points per lane.
pub struct WaveformPaintCache {
    envelopes: Arc<Vec<WaveformEnvelope>>,
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    key: (u64, u64, u64, WaveformAmplitudeScale, bool),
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
                source_start: input.source_start,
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

/// Paints the lanes into `bounds`, rebuilding the paths only when an input changed.
pub fn paint_waveform(
    input: &WaveformPaintInput,
    cache: &RefCell<Option<WaveformPaintCache>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let scale_factor = window.scale_factor();
    let key = (
        input.source_start.to_bits(),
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
