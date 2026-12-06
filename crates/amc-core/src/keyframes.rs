use crate::command::TrimPlan;
use serde::{Deserialize, Serialize};

/// Sorted index of video keyframe (I-frame) timestamps in seconds (Swift `TimelineKeyframeService.swift`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyframeIndex {
    pub timestamps: Vec<f64>,
}

impl KeyframeIndex {
    pub fn from_unsorted(mut timestamps: Vec<f64>) -> Self {
        timestamps.retain(|t| t.is_finite() && *t >= 0.0);
        timestamps.sort_by(|a, b| a.total_cmp(b));
        timestamps.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        Self { timestamps }
    }

    pub fn is_empty(&self) -> bool {
        self.timestamps.is_empty()
    }

    pub fn len(&self) -> usize {
        self.timestamps.len()
    }

    /// Average GOP duration between consecutive keyframes in seconds.
    pub fn average_gop_seconds(&self) -> Option<f64> {
        if self.timestamps.len() < 2 {
            return None;
        }
        let span = self.timestamps.last()? - self.timestamps.first()?;
        if span <= 0.0 {
            return None;
        }
        Some(span / (self.timestamps.len() - 1) as f64)
    }

    /// Returns the nearest keyframe strictly before `time_secs` (with a small epsilon so repeated clicks keep stepping back).
    pub fn previous_before(&self, time_secs: f64) -> Option<f64> {
        const EPS: f64 = 0.02;
        let idx = self
            .timestamps
            .partition_point(|&t| t < time_secs - EPS);
        if idx == 0 {
            None
        } else {
            Some(self.timestamps[idx - 1])
        }
    }

    /// Returns the nearest keyframe strictly after `time_secs`.
    pub fn next_after(&self, time_secs: f64) -> Option<f64> {
        const EPS: f64 = 0.02;
        let idx = self
            .timestamps
            .partition_point(|&t| t <= time_secs + EPS);
        self.timestamps.get(idx).copied()
    }

    /// Returns the closest keyframe to `time_secs`.
    pub fn nearest(&self, time_secs: f64) -> Option<f64> {
        if self.timestamps.is_empty() {
            return None;
        }
        let idx = self.timestamps.partition_point(|&t| t < time_secs);
        match (idx.checked_sub(1).and_then(|i| self.timestamps.get(i)), self.timestamps.get(idx)) {
            (Some(&prev), Some(&next)) => {
                if (time_secs - prev).abs() <= (next - time_secs).abs() {
                    Some(prev)
                } else {
                    Some(next)
                }
            }
            (Some(&prev), None) => Some(prev),
            (None, Some(&next)) => Some(next),
            (None, None) => None,
        }
    }

    /// Returns the keyframe at or immediately before `time_secs` (ideal for lossless Stream Copy trim-in).
    pub fn floor_at_or_before(&self, time_secs: f64) -> Option<f64> {
        let idx = self.timestamps.partition_point(|&t| t <= time_secs + 1e-3);
        if idx == 0 {
            self.timestamps.first().copied()
        } else {
            Some(self.timestamps[idx - 1])
        }
    }

    /// Returns the keyframe at or immediately after `time_secs` (ideal for lossless Stream Copy trim-out).
    pub fn ceil_at_or_after(&self, time_secs: f64) -> Option<f64> {
        let idx = self.timestamps.partition_point(|&t| t < time_secs - 1e-3);
        self.timestamps
            .get(idx)
            .copied()
            .or_else(|| self.timestamps.last().copied())
    }

    /// Snaps a `TrimPlan` so `start` aligns to the preceding keyframe and `end` aligns to the following keyframe
    /// (preserving all frames inside the requested trim range for lossless Stream Copy).
    pub fn snap_trim_lossless(&self, trim: &TrimPlan, duration: Option<f64>) -> TrimPlan {
        if self.timestamps.is_empty() {
            return trim.clone();
        }
        let snapped_start = trim
            .start
            .and_then(|s| self.floor_at_or_before(s));
        let mut snapped_end = trim
            .end
            .and_then(|e| self.ceil_at_or_after(e));

        if let (Some(s), Some(e)) = (snapped_start, snapped_end)
            && e <= s
        {
            snapped_end = self.next_after(s).or(duration);
        }
        TrimPlan {
            start: snapped_start,
            end: snapped_end,
        }
    }
}

/// Parses `ffprobe` packet output from either:
/// - `-show_entries packet=pts_time,flags -of csv=p=0` (filters to rows whose flags contain `'K'`)
/// - or plain single-column `pts_time` rows (`0.000000\n2.000000`).
pub fn parse_keyframe_timestamps(stdout: &str) -> KeyframeIndex {
    let mut times = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut cols = trimmed.split(',');
        let first_col = cols.next().unwrap_or("").trim();
        if first_col.is_empty() || first_col.eq_ignore_ascii_case("N/A") {
            continue;
        }
        if let Some(flags_col) = cols.next().map(str::trim).filter(|s| !s.is_empty())
            && !flags_col.contains('K')
        {
            continue;
        }
        if let Ok(ts) = first_col.parse::<f64>()
            && ts.is_finite()
            && ts >= 0.0
        {
            times.push(ts);
        }
    }
    KeyframeIndex::from_unsorted(times)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_queries_keyframes_and_snaps_trim() {
        let raw = "0.000000\n2.000000,\n4.000000\nN/A\n6.000000\n2.000000\n";
        let idx = parse_keyframe_timestamps(raw);
        assert_eq!(idx.timestamps, vec![0.0, 2.0, 4.0, 6.0]);
        assert!((idx.average_gop_seconds().unwrap() - 2.0).abs() < 1e-6);

        assert_eq!(idx.previous_before(4.0), Some(2.0));
        assert_eq!(idx.previous_before(3.5), Some(2.0));
        assert_eq!(idx.previous_before(0.0), None);
        assert_eq!(idx.next_after(2.0), Some(4.0));
        assert_eq!(idx.next_after(5.9), Some(6.0));
        assert_eq!(idx.next_after(6.0), None);
        assert_eq!(idx.nearest(2.8), Some(2.0));
        assert_eq!(idx.nearest(3.2), Some(4.0));

        let trim = TrimPlan {
            start: Some(2.4),
            end: Some(4.3),
        };
        let snapped = idx.snap_trim_lossless(&trim, Some(8.0));
        assert_eq!(snapped.start, Some(2.0));
        assert_eq!(snapped.end, Some(6.0));
    }
}
