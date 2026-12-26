//! Shared `libmpv` player utilities reused across `MpvPreviewView`, `FullscreenPlayerView`,
//! and `MergeView` to keep frame conversion, scrub coalescing, audio meter peak decay, and
//! non-blocking teardown consistent.

use amc_core::{AudioMeterSample, AudioMeterTrack, METER_FLOOR_DB};
use amc_media::{MpvFrame, MpvPlayer};
use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::sync::{Arc, Mutex};

/// Coalesced UI-to-render-thread scrub/playback control state so high-frequency pointer drags
/// and resize events never block the GPUI UI thread waiting on `MpvPlayer`'s mutex.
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

/// Converts a native BGRA8 `MpvFrame` (from `MpvPlayer::render_bgra`) directly into a
/// GPUI `RenderImage` with zero per-pixel channel swapping.
pub fn mpv_bgra_frame_to_render_image(frame: MpvFrame) -> Option<Arc<RenderImage>> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let buf = RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    Some(Arc::new(RenderImage::new(smallvec![Frame::new(buf)])))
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

/// Updates multi-channel VU peak-hold bars with smooth decay and returns `true` if any bar moved
/// enough to warrant a repaint.
pub(crate) fn update_peak_hold_bars(
    peak_hold_db: &mut [f32],
    meter: &AudioMeterTrack,
    paused: bool,
    position: f64,
) -> bool {
    let ch_n = meter.channel_count();
    let sample = if !paused {
        meter.sample_at(position).unwrap_or_default()
    } else {
        AudioMeterSample::default()
    };
    let mut changed = false;
    for (ch, slot) in peak_hold_db.iter_mut().enumerate().take(ch_n) {
        let prev = *slot;
        let next = (prev - 0.6).max(sample.peak_db(ch)).max(METER_FLOOR_DB);
        *slot = next;
        if (prev - next).abs() > 0.05 {
            changed = true;
        }
    }
    changed
}

/// Stops and drops an `MpvPlayer` off the UI thread so `mpv_terminate_destroy` + MoltenVK teardown
/// never stall GPUI/AppKit (`MetalLayerKeepalive` dispatches `objc_release` back to the main queue).
pub(crate) fn dispose_player_async(player: Arc<Mutex<MpvPlayer>>) {
    if let Ok(guard) = player.try_lock() {
        let _ = guard.set_paused(true);
        let _ = guard.stop();
    }
    std::thread::spawn(move || {
        if let Ok(guard) = player.lock() {
            let _ = guard.set_paused(true);
            let _ = guard.stop();
        }
        drop(player);
    });
}
