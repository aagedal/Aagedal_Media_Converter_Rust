//! Pure trim-range geometry shared by the timeline drags and the I/O keys in the trim view and
//! the fullscreen player (ported from Swift `TrimEditor.swift` and `TrimTimelineView.selectRange`).
//!
//! Times are in seconds. `step` is the snapping grid (one frame for video) and also the shortest
//! range allowed, so a trim can never collapse to zero length.
//!
//! A duration of zero means it is not known yet (the player is still loading, or the media has
//! none). Times are then bounded only at zero, so a trim point is never pulled to the start.

/// Slack for comparisons against the one-step minimum, so a range built on the frame grid is not
/// rejected because of floating-point rounding (for example `5.0 - 4.96` is just below `0.04`).
const EPSILON: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimEditor {
    duration: f64,
    step: f64,
}

impl TrimEditor {
    /// Grid used when the frame rate is unknown or the source has no video.
    pub const FALLBACK_STEP: f64 = 0.01;

    pub fn new(duration: f64, step: f64) -> Self {
        Self {
            duration: if duration.is_finite() {
                duration.max(0.0)
            } else {
                0.0
            },
            step: if step.is_finite() && step > 0.0 {
                step
            } else {
                Self::FALLBACK_STEP
            },
        }
    }

    /// One-frame grid for `frame_rate`; pass `None` for audio-only media to use
    /// [`Self::FALLBACK_STEP`].
    pub fn with_frame_rate(duration: f64, frame_rate: Option<f64>) -> Self {
        let step = frame_rate
            .filter(|fps| fps.is_finite() && *fps > 0.0)
            .map(|fps| 1.0 / fps)
            .unwrap_or(Self::FALLBACK_STEP);
        Self::new(duration, step)
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// Latest time a point may sit at: the duration, or no limit while it is unknown.
    fn end_limit(&self) -> f64 {
        if self.duration > 0.0 {
            self.duration
        } else {
            f64::INFINITY
        }
    }

    pub fn step(&self) -> f64 {
        self.step
    }

    /// Shortest allowed range; never more than the whole duration.
    pub fn minimum_length(&self) -> f64 {
        self.step.min(self.end_limit())
    }

    pub fn snap(&self, time: f64) -> f64 {
        (time / self.step).round() * self.step
    }

    pub fn clamped_time(&self, time: f64) -> f64 {
        let time = if time.is_finite() { time } else { 0.0 };
        time.max(0.0).min(self.end_limit())
    }

    /// Start handle moved to `time`, snapped and kept at least one step before `end`.
    pub fn start(&self, time: f64, end: f64) -> f64 {
        self.snap(time)
            .max(0.0)
            .min((end - self.minimum_length()).max(0.0))
    }

    /// End handle moved to `time`, snapped and kept at least one step after `start`.
    pub fn end(&self, time: f64, start: f64) -> f64 {
        self.snap(time)
            .min(self.end_limit())
            .max(self.end_limit().min(start + self.minimum_length()))
    }

    /// Grows (positive) or shrinks (negative) both ends by the same snapped amount. Growth stops
    /// when either end reaches the media bounds, so the range stays centered on the original.
    pub fn symmetric(&self, start: f64, end: f64, growth: f64) -> (f64, f64) {
        // Limits are whole steps, so a range on the grid stays on it when it hits a limit.
        let max_growth = self.whole_steps(start.min(self.end_limit() - end));
        let min_growth = -self.whole_steps(((end - start) - self.minimum_length()) / 2.0);
        let applied = self.snap(growth).max(min_growth).min(max_growth);
        (start - applied, end + applied)
    }

    /// The longest whole number of steps that fits in `length`; zero for negative lengths.
    fn whole_steps(&self, length: f64) -> f64 {
        if length <= 0.0 {
            return 0.0;
        }
        // Tolerate rounding error so an exact multiple of the step is not cut short.
        (length / self.step + EPSILON).floor() * self.step
    }

    /// Moves the whole range by a snapped offset, keeping its length exactly.
    pub fn slid(&self, start: f64, end: f64, offset: f64) -> (f64, f64) {
        let applied = self.snap(offset).max(-start).min(self.end_limit() - end);
        (start + applied, end + applied)
    }

    /// Range between a (snapped) `anchor` and the pointer at `time`, in either direction, at
    /// least one step long (Cmd/Ctrl-drag range select).
    pub fn select_range(&self, anchor: f64, time: f64) -> (f64, f64) {
        let snapped = self.clamped_time(self.snap(time));
        let mut start = anchor.min(snapped);
        let mut end = anchor.max(snapped);
        if end - start < self.minimum_length() {
            end = self.end_limit().min(start + self.minimum_length());
            start = (end - self.minimum_length()).max(0.0);
        }
        (start, end)
    }

    /// Trim start as stored on the item: `None` within half a step of the beginning.
    pub fn stored_start(&self, time: f64) -> Option<f64> {
        let time = self.clamped_time(time);
        (time >= self.step / 2.0).then_some(time)
    }

    /// Trim end as stored on the item: `None` within half a step of the end.
    pub fn stored_end(&self, time: f64) -> Option<f64> {
        let time = self.clamped_time(time);
        (time <= self.end_limit() - self.step / 2.0).then_some(time)
    }

    /// Sets the in-point at `time` (I key, or a timeline write). An in-point at or after the
    /// out-point clears the out-point instead of collapsing the range.
    pub fn setting_in(&self, time: f64, end: Option<f64>) -> (Option<f64>, Option<f64>) {
        let start = self
            .clamped_time(time)
            .min((self.end_limit() - self.minimum_length()).max(0.0));
        let stored_start = self.stored_start(start);
        match end {
            Some(end) if end - start >= self.minimum_length() - EPSILON => {
                (stored_start, Some(end))
            }
            _ => (stored_start, None),
        }
    }

    /// Sets the out-point at `time` (O key, or a timeline write). An out-point at or before the
    /// in-point clears the in-point instead of collapsing the range.
    pub fn setting_out(&self, time: f64, start: Option<f64>) -> (Option<f64>, Option<f64>) {
        let end = self
            .clamped_time(time)
            .max(self.end_limit().min(self.minimum_length()));
        let stored_end = self.stored_end(end);
        match start {
            Some(start) if end - start >= self.minimum_length() - EPSILON => {
                (Some(start), stored_end)
            }
            _ => (None, stored_end),
        }
    }

    /// Writes a whole `start..end` range over the stored `current` points in an order that never
    /// momentarily crosses them (Swift `TrimTimelineView.setRange`), returning the stored pair.
    pub fn setting_range(
        &self,
        start: f64,
        end: f64,
        current: (Option<f64>, Option<f64>),
    ) -> (Option<f64>, Option<f64>) {
        let current_end = current.1.unwrap_or(self.end_limit());
        if start >= current_end {
            let (_, end) = self.setting_out(end, current.0);
            self.setting_in(start, end)
        } else {
            let (start, _) = self.setting_in(start, current.1);
            self.setting_out(end, start)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACC: f64 = 1e-9;

    /// 10 s at 25 fps: one frame is 0.04 s.
    fn editor() -> TrimEditor {
        TrimEditor::with_frame_rate(10.0, Some(25.0))
    }

    fn close(got: f64, want: f64) {
        assert!((got - want).abs() < ACC, "got {got}, want {want}");
    }

    fn close_opt(got: Option<f64>, want: f64) {
        close(got.expect("expected a stored point"), want);
    }

    #[test]
    fn step_is_one_frame_or_the_fallback() {
        close(editor().step(), 0.04);
        close(
            TrimEditor::with_frame_rate(10.0, Some(30000.0 / 1001.0)).step(),
            1001.0 / 30000.0,
        );
        assert_eq!(
            TrimEditor::with_frame_rate(10.0, None).step(),
            TrimEditor::FALLBACK_STEP
        );
        assert_eq!(
            TrimEditor::with_frame_rate(10.0, Some(0.0)).step(),
            TrimEditor::FALLBACK_STEP
        );
        assert_eq!(TrimEditor::new(f64::NAN, 0.04).duration(), 0.0);
    }

    #[test]
    fn handles_snap_to_a_one_frame_grid_and_keep_one_frame_apart() {
        let e = editor();
        close(e.start(1.013, 5.0), 1.0);
        close(e.start(6.0, 5.0), 4.96);
        close(e.start(-1.0, 5.0), 0.0);

        close(e.end(4.987, 1.0), 5.0);
        close(e.end(0.5, 1.0), 1.04);
        close(e.end(12.0, 1.0), 10.0);
    }

    #[test]
    fn minimum_length_is_one_frame_but_never_more_than_the_duration() {
        close(editor().minimum_length(), 0.04);
        close(TrimEditor::with_frame_rate(0.02, Some(25.0)).minimum_length(), 0.02);
    }

    #[test]
    fn symmetric_scaling_stops_evenly_at_the_bounds() {
        let e = editor();
        let (s, en) = e.symmetric(2.0, 9.0, 3.0);
        close(s, 1.0);
        close(en, 10.0);

        // 50 frames can only shrink evenly to 2 frames; 51 frames shrink to 1.
        let (s, en) = e.symmetric(4.0, 6.0, -5.0);
        close(s, 4.96);
        close(en, 5.04);
        let (s, en) = e.symmetric(4.0, 6.04, -5.0);
        close(s, 5.0);
        close(en, 5.04);
    }

    #[test]
    fn symmetric_growth_stays_on_the_grid_at_an_off_grid_end() {
        let e = TrimEditor::with_frame_rate(10.013, Some(25.0));
        let (s, en) = e.symmetric(2.0, 9.0, 3.0);
        close(s, 1.0);
        close(en, 10.0);
    }

    #[test]
    fn sliding_keeps_the_range_length_exactly() {
        let e = editor();
        let (s, en) = e.slid(1.013, 3.027, 0.51);
        close(en - s, 2.014);
        close(s, 1.013 + 0.52);

        let (s, en) = e.slid(1.013, 3.027, -5.0);
        close(s, 0.0);
        close(en, 2.014);

        let (s, en) = e.slid(1.0, 3.0, 20.0);
        close(s, 8.0);
        close(en, 10.0);
    }

    #[test]
    fn range_select_works_in_both_directions_and_keeps_one_frame() {
        let e = editor();
        let (s, en) = e.select_range(2.0, 4.013);
        close(s, 2.0);
        close(en, 4.0);
        let (s, en) = e.select_range(4.0, 1.987);
        close(s, 2.0);
        close(en, 4.0);
        let (s, en) = e.select_range(3.0, 3.001);
        close(s, 3.0);
        close(en, 3.04);
        let (s, en) = e.select_range(10.0, 10.0);
        close(s, 9.96);
        close(en, 10.0);
    }

    #[test]
    fn in_point_after_the_out_point_clears_the_out_point() {
        let e = editor();
        assert_eq!(e.setting_in(7.0, Some(5.0)), (Some(7.0), None));
        assert_eq!(e.setting_in(5.0, Some(5.0)), (Some(5.0), None));
        assert_eq!(e.setting_in(2.0, Some(5.0)), (Some(2.0), Some(5.0)));
        // Less than one frame before the out-point also clears it.
        assert_eq!(e.setting_in(4.98, Some(5.0)), (Some(4.98), None));
    }

    #[test]
    fn out_point_before_the_in_point_clears_the_in_point() {
        let e = editor();
        assert_eq!(e.setting_out(2.0, Some(4.0)), (None, Some(2.0)));
        assert_eq!(e.setting_out(6.0, Some(4.0)), (Some(4.0), Some(6.0)));
        assert_eq!(e.setting_out(4.0, Some(4.0)), (None, Some(4.0)));
    }

    #[test]
    fn a_one_frame_range_on_the_grid_survives_rounding() {
        let e = editor();
        let start = e.snap(4.96);
        let end = e.snap(5.0);
        assert_eq!(e.setting_out(end, Some(start)).0, Some(start));
        assert_eq!(e.setting_in(start, Some(end)).1, Some(end));
    }

    #[test]
    fn points_within_half_a_frame_of_the_edges_are_untrimmed() {
        let e = editor();
        assert_eq!(e.setting_in(0.015, None).0, None);
        assert_eq!(e.setting_in(0.019, None).0, None);
        close_opt(e.setting_in(0.02, None).0, 0.02);
        close_opt(e.setting_in(0.04, None).0, 0.04);
        assert_eq!(e.setting_out(9.985, None).1, None);
        assert_eq!(e.setting_out(9.981, None).1, None);
        close_opt(e.setting_out(9.96, None).1, 9.96);
    }

    #[test]
    fn in_point_at_the_very_end_leaves_one_frame() {
        let (start, end) = editor().setting_in(10.0, None);
        close_opt(start, 9.96);
        assert_eq!(end, None);
        let (start, end) = editor().setting_out(0.0, None);
        assert_eq!(start, None);
        close_opt(end, 0.04);
    }

    #[test]
    fn an_unknown_duration_never_pulls_points_to_the_start() {
        // While the player loads (duration 0), I/O must not clamp to 0 and erase the trim.
        let e = TrimEditor::with_frame_rate(0.0, Some(25.0));
        close(e.minimum_length(), 0.04);
        assert_eq!(e.setting_out(5.0, Some(2.0)), (Some(2.0), Some(5.0)));
        assert_eq!(e.setting_in(2.0, Some(5.0)), (Some(2.0), Some(5.0)));
        // A point past any real end is kept, since the end is not known.
        assert_eq!(e.setting_out(600.0, None), (None, Some(600.0)));
        assert_eq!(e.setting_in(600.0, None), (Some(600.0), None));
        // Crossing the other point still clears it, as with a known duration.
        assert_eq!(e.setting_out(1.0, Some(2.0)), (None, Some(1.0)));
        assert_eq!(e.setting_in(6.0, Some(5.0)), (Some(6.0), None));
        // Whole-range writes keep both points too.
        assert_eq!(
            e.setting_range(6.0, 8.0, (Some(1.0), Some(3.0))),
            (Some(6.0), Some(8.0))
        );
    }

    #[test]
    fn setting_a_range_never_crosses_the_current_points() {
        let e = editor();
        // Moving a range past the current out-point writes the out-point first.
        assert_eq!(
            e.setting_range(6.0, 8.0, (Some(1.0), Some(3.0))),
            (Some(6.0), Some(8.0))
        );
        assert_eq!(
            e.setting_range(1.0, 3.0, (Some(6.0), Some(8.0))),
            (Some(1.0), Some(3.0))
        );
        // Full-length ranges store as untrimmed.
        assert_eq!(e.setting_range(0.0, 10.0, (Some(2.0), Some(4.0))), (None, None));
    }
}
