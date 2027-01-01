use crate::adjustments::MediaAdjustments;
use crate::command::TrimPlan;
use crate::crop::CropRect;
use crate::metadata::{format_bytes, format_duration};
use crate::preset::ExportPreset;
use crate::queue::{ConversionStatus, QueueItem};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Outcome of a recorded encode entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncodeOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

impl EncodeOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Succeeded => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }
}

/// Snapshot of probed source media facts recorded at encode time (Swift `SourceFacts` parity).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EncodeSourceFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_channels: Option<u32>,
}

impl EncodeSourceFacts {
    pub fn from_metadata(meta: &crate::metadata::MediaMetadata) -> Self {
        let v = meta.primary_video();
        let a = meta.audio_streams.first();
        let (width, height) = v
            .and_then(|vs| vs.oriented_dimensions())
            .map(|(w, h)| (Some(w), Some(h)))
            .unwrap_or((None, None));
        let container = meta
            .format_name
            .as_deref()
            .and_then(|s| s.split(',').next())
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty());
        Self {
            container,
            video_codec: v.and_then(|vs| vs.codec.as_deref()).map(|s| s.to_uppercase()),
            audio_codec: a.and_then(|au| au.codec.as_deref()).map(|s| s.to_uppercase()),
            width,
            height,
            fps: v.and_then(|vs| vs.frame_rate.as_ref()).map(|f| f.as_f64()),
            audio_channels: a.and_then(|au| au.channels),
        }
    }

    pub fn resolution_bucket(&self) -> &'static str {
        let Some(h) = self.height else {
            return if self.audio_codec.is_some() {
                "Audio Only"
            } else {
                "Unknown"
            };
        };
        let w = self.width.unwrap_or(0);
        let long = w.max(h);
        if long >= 3800 || h >= 2160 {
            "4K UHD+"
        } else if long >= 2500 || h >= 1440 {
            "1440p / 2.5K"
        } else if long >= 1900 || h >= 1080 {
            "1080p HD"
        } else if long >= 1260 || h >= 720 {
            "720p HD"
        } else {
            "SD (<720p)"
        }
    }

    pub fn summary_line(&self) -> String {
        let mut parts = Vec::new();
        if let (Some(w), Some(h)) = (self.width, self.height) {
            parts.push(format!("{w}×{h}"));
        }
        if let Some(fps) = self.fps
            && fps.is_finite()
            && fps > 0.0
        {
            if (fps - fps.round()).abs() < 0.01 {
                parts.push(format!("{} fps", fps.round() as i64));
            } else {
                parts.push(format!("{fps:.2} fps"));
            }
        }
        if let Some(vc) = &self.video_codec {
            parts.push(vc.clone());
        }
        if let Some(ac) = &self.audio_codec {
            let ch = match self.audio_channels {
                Some(1) => " Mono".to_string(),
                Some(2) => " Stereo".to_string(),
                Some(n) => format!(" {n}ch"),
                None => String::new(),
            };
            parts.push(format!("{ac}{ch}"));
        }
        parts.join(" · ")
    }
}

/// Time-range filter for Encode Statistics (ported from Swift `StatisticsPeriod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StatisticsPeriod {
    Days7,
    Days30,
    Days90,
    Year1,
    #[default]
    AllTime,
}

impl StatisticsPeriod {
    pub const ALL: &'static [Self] = &[
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Year1,
        Self::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7 Days",
            Self::Days30 => "30 Days",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
            Self::AllTime => "All Time",
        }
    }

    pub fn cutoff_utc(self, now_utc: u64) -> Option<u64> {
        let days = match self {
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Year1 => 365,
            Self::AllTime => return None,
        };
        Some(now_utc.saturating_sub(days * 86_400))
    }
}

/// One time-bucket bar in the Encodes-over-Time chart (`EncodeStatisticsChart` parity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatisticsTimelineBucket {
    pub label: String,
    pub succeeded: usize,
    pub failed: usize,
    pub other: usize,
}

impl StatisticsTimelineBucket {
    pub fn total(&self) -> usize {
        self.succeeded + self.failed + self.other
    }
}

/// Generic ranked breakdown row (Top Codecs / Top Containers / Top Resolutions / By Device).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryStatsRow {
    pub label: String,
    pub count: usize,
    pub output_bytes: u64,
}

/// Persistent record of a completed/failed encode (ported from Swift `EncodeHistoryModels.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodeHistoryEntry {
    pub id: Uuid,
    /// UTC epoch seconds when the encode finished.
    pub timestamp_utc: u64,
    pub source_path: PathBuf,
    pub output_path: Option<PathBuf>,
    pub preset_name: String,
    pub outcome: EncodeOutcome,
    pub input_size_bytes: u64,
    pub output_size_bytes: u64,
    pub media_duration_secs: Option<f64>,
    pub encode_duration_secs: f64,
    pub error_message: Option<String>,
    /// Optional stable device ID for cross-machine Encode History Sync (Swift 4.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// Optional human-readable hostname for cross-machine Encode History Sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    /// All input source paths for multi-input merges, stitches, or group concatenations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_paths: Vec<PathBuf>,
    /// Marks entries produced by a multi-clip merge/stitch workflow.
    #[serde(default)]
    pub is_merge: bool,
    /// Optional package descriptor (e.g. DCP/IMF content kind, issuer, profile, or image-sequence info).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_metadata: Option<String>,
    /// Optional source URL preserved from `yt-dlp` / `yt-dlp-rs` downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// Optional app launch session ID for grouping history records by session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    /// Probed source media facts captured at encode time (video/audio codec, resolution, fps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_facts: Option<EncodeSourceFacts>,
    /// Full item recipe snapshot so Re-queue restores trim, crop, adjustments, routing & overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<SavedQueueItem>,
    /// Name of the queue group the item belonged to when it was encoded (Swift `groupName`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
}

impl EncodeHistoryEntry {
    pub fn file_name(&self) -> String {
        let base = self
            .source_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_string();
        if self.source_paths.len() > 1 {
            format!("{base} (+{} clips)", self.source_paths.len() - 1)
        } else {
            base
        }
    }

    /// Bytes saved (`input - output`), negative if output grew larger.
    pub fn bytes_saved(&self) -> i64 {
        self.input_size_bytes as i64 - self.output_size_bytes as i64
    }

    /// Compression ratio (`output / input`), `None` when input is 0 bytes.
    pub fn size_ratio(&self) -> Option<f64> {
        if self.input_size_bytes == 0 || self.output_size_bytes == 0 {
            return None;
        }
        Some(self.output_size_bytes as f64 / self.input_size_bytes as f64)
    }

    /// Effective realtime speed factor (`media_duration / encode_duration`).
    pub fn speed_factor(&self) -> Option<f64> {
        let dur = self.media_duration_secs?;
        if dur <= 0.0 || self.encode_duration_secs <= 0.01 {
            return None;
        }
        Some(dur / self.encode_duration_secs)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetStatsRow {
    pub preset_name: String,
    pub count: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
}

/// Preserved monthly aggregate folded from entries pruned by retention policy
/// (ported from Swift `EncodeStatistics.MonthlyRollup`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonthlyRollup {
    /// Calendar month key (`YYYY-MM`).
    pub month: String,
    pub succeeded_jobs: usize,
    pub failed_jobs: usize,
    pub cancelled_jobs: usize,
    pub interrupted_jobs: usize,
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub total_media_duration_secs: f64,
    pub total_encode_duration_secs: f64,
}

impl MonthlyRollup {
    pub fn total_jobs(&self) -> usize {
        self.succeeded_jobs + self.failed_jobs + self.cancelled_jobs + self.interrupted_jobs
    }

    pub fn fold_entry(&mut self, entry: &EncodeHistoryEntry) {
        match entry.outcome {
            EncodeOutcome::Succeeded => {
                self.succeeded_jobs += 1;
                self.total_input_bytes = self.total_input_bytes.saturating_add(entry.input_size_bytes);
                self.total_output_bytes = self.total_output_bytes.saturating_add(entry.output_size_bytes);
                if let Some(d) = entry.media_duration_secs {
                    self.total_media_duration_secs += d.max(0.0);
                }
                self.total_encode_duration_secs += entry.encode_duration_secs.max(0.0);
            }
            EncodeOutcome::Failed => self.failed_jobs += 1,
            EncodeOutcome::Cancelled => self.cancelled_jobs += 1,
            EncodeOutcome::Interrupted => self.interrupted_jobs += 1,
        }
    }
}

/// Aggregate statistics derived from encode history (ported from Swift `EncodeStatistics.swift`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EncodeStatistics {
    pub total_jobs: usize,
    pub succeeded_jobs: usize,
    pub failed_jobs: usize,
    pub cancelled_jobs: usize,
    pub interrupted_jobs: usize,
    #[serde(default)]
    pub unexpected_exits: usize,
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub total_media_duration_secs: f64,
    pub total_encode_duration_secs: f64,
    pub by_preset: Vec<PresetStatsRow>,
    #[serde(default)]
    pub timeline: Vec<StatisticsTimelineBucket>,
    #[serde(default)]
    pub by_video_codec: Vec<CategoryStatsRow>,
    #[serde(default)]
    pub by_container: Vec<CategoryStatsRow>,
    #[serde(default)]
    pub by_resolution: Vec<CategoryStatsRow>,
    #[serde(default)]
    pub by_device: Vec<CategoryStatsRow>,
}

impl EncodeStatistics {
    pub fn from_entries(entries: &[EncodeHistoryEntry]) -> Self {
        Self::from_entries_filtered(entries, StatisticsPeriod::AllTime, None, now_utc_secs())
    }

    pub fn from_entries_filtered(
        entries: &[EncodeHistoryEntry],
        period: StatisticsPeriod,
        device_filter: Option<&str>,
        now_utc: u64,
    ) -> Self {
        let cutoff = period.cutoff_utc(now_utc);
        let filtered: Vec<&EncodeHistoryEntry> = entries
            .iter()
            .filter(|e| cutoff.is_none_or(|c| e.timestamp_utc >= c))
            .filter(|e| {
                let Some(dev) = device_filter else {
                    return true;
                };
                e.machine_name
                    .as_deref()
                    .or(e.device_id.as_deref())
                    .unwrap_or("This Machine")
                    == dev
            })
            .collect();

        let mut stats = Self {
            total_jobs: filtered.len(),
            ..Default::default()
        };
        let mut preset_map: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new();
        let mut codec_map: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut container_map: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut res_map: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut device_map: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut timeline_map: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
        let bucket_monthly = matches!(period, StatisticsPeriod::Year1 | StatisticsPeriod::AllTime);
        // Zero-fill calendar day/month buckets for bounded periods so idle days aren't skipped
        match period {
            StatisticsPeriod::Days7 => {
                for offset in (0..7u64).rev() {
                    let day_key = format_utc_timestamp(now_utc.saturating_sub(offset * 86_400));
                    if let Some(k) = day_key.get(..10) {
                        timeline_map.entry(k.to_string()).or_insert((0, 0, 0));
                    }
                }
            }
            StatisticsPeriod::Days30 => {
                for offset in (0..30u64).rev() {
                    let day_key = format_utc_timestamp(now_utc.saturating_sub(offset * 86_400));
                    if let Some(k) = day_key.get(..10) {
                        timeline_map.entry(k.to_string()).or_insert((0, 0, 0));
                    }
                }
            }
            StatisticsPeriod::Year1 => {
                for offset in (0..12u64).rev() {
                    let month_ts = now_utc.saturating_sub(offset * 30 * 86_400);
                    let month_key = format_utc_timestamp(month_ts);
                    if let Some(k) = month_key.get(..7) {
                        timeline_map.entry(k.to_string()).or_insert((0, 0, 0));
                    }
                }
            }
            StatisticsPeriod::Days90 | StatisticsPeriod::AllTime => {}
        }

        for entry in filtered {
            let ts_str = format_utc_timestamp(entry.timestamp_utc);
            let bucket_key = if bucket_monthly {
                ts_str.get(..7).unwrap_or("Unknown").to_string()
            } else {
                ts_str.get(..10).unwrap_or("Unknown").to_string()
            };
            let tb = timeline_map.entry(bucket_key).or_insert((0, 0, 0));

            let dev_name = entry
                .machine_name
                .clone()
                .or_else(|| entry.device_id.clone())
                .unwrap_or_else(|| "This Machine".to_string());
            let drow = device_map.entry(dev_name).or_insert((0, 0));
            drow.0 += 1;
            drow.1 = drow.1.saturating_add(entry.output_size_bytes);

            match entry.outcome {
                EncodeOutcome::Succeeded => {
                    stats.succeeded_jobs += 1;
                    tb.0 += 1;
                    stats.total_input_bytes = stats
                        .total_input_bytes
                        .saturating_add(entry.input_size_bytes);
                    stats.total_output_bytes = stats
                        .total_output_bytes
                        .saturating_add(entry.output_size_bytes);
                    if let Some(dur) = entry.media_duration_secs {
                        stats.total_media_duration_secs += dur.max(0.0);
                    }
                    stats.total_encode_duration_secs += entry.encode_duration_secs.max(0.0);
                    let row = preset_map
                        .entry(entry.preset_name.clone())
                        .or_insert((0, 0, 0));
                    row.0 += 1;
                    row.1 = row.1.saturating_add(entry.input_size_bytes);
                    row.2 = row.2.saturating_add(entry.output_size_bytes);

                    if let Some(facts) = &entry.source_facts {
                        if let Some(vc) = &facts.video_codec {
                            let r = codec_map.entry(vc.clone()).or_insert((0, 0));
                            r.0 += 1;
                            r.1 = r.1.saturating_add(entry.output_size_bytes);
                        }
                        let res = facts.resolution_bucket().to_string();
                        let rr = res_map.entry(res).or_insert((0, 0));
                        rr.0 += 1;
                        rr.1 = rr.1.saturating_add(entry.output_size_bytes);
                    }
                    let cont = entry
                        .output_path
                        .as_ref()
                        .and_then(|p| p.extension())
                        .and_then(|e| e.to_str())
                        .map(|e| e.to_uppercase())
                        .or_else(|| entry.source_facts.as_ref().and_then(|f| f.container.clone()))
                        .unwrap_or_else(|| "OTHER".to_string());
                    let cr = container_map.entry(cont).or_insert((0, 0));
                    cr.0 += 1;
                    cr.1 = cr.1.saturating_add(entry.output_size_bytes);
                }
                EncodeOutcome::Failed => {
                    stats.failed_jobs += 1;
                    tb.1 += 1;
                }
                EncodeOutcome::Cancelled => {
                    stats.cancelled_jobs += 1;
                    tb.2 += 1;
                }
                EncodeOutcome::Interrupted => {
                    stats.interrupted_jobs += 1;
                    tb.2 += 1;
                }
            }
        }

        let mut rows: Vec<PresetStatsRow> = preset_map
            .into_iter()
            .map(|(preset_name, (count, input_bytes, output_bytes))| PresetStatsRow {
                preset_name,
                count,
                input_bytes,
                output_bytes,
            })
            .collect();
        rows.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.preset_name.cmp(&b.preset_name)));
        stats.by_preset = rows;

        let into_cat = |map: BTreeMap<String, (usize, u64)>| -> Vec<CategoryStatsRow> {
            let mut v: Vec<CategoryStatsRow> = map
                .into_iter()
                .map(|(label, (count, output_bytes))| CategoryStatsRow {
                    label,
                    count,
                    output_bytes,
                })
                .collect();
            v.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
            v
        };
        stats.by_video_codec = into_cat(codec_map);
        stats.by_container = into_cat(container_map);
        stats.by_resolution = into_cat(res_map);
        stats.by_device = into_cat(device_map);
        stats.timeline = timeline_map
            .into_iter()
            .map(|(label, (succeeded, failed, other))| StatisticsTimelineBucket {
                label,
                succeeded,
                failed,
                other,
            })
            .collect();
        // Cap displayed timeline buckets to the most recent 30 buckets
        if stats.timeline.len() > 30 {
            let start = stats.timeline.len() - 30;
            stats.timeline = stats.timeline[start..].to_vec();
        }
        stats
    }

    pub fn net_bytes_saved(&self) -> i64 {
        self.total_input_bytes as i64 - self.total_output_bytes as i64
    }

    pub fn savings_percent(&self) -> Option<f64> {
        if self.total_input_bytes == 0 {
            return None;
        }
        Some((self.net_bytes_saved() as f64 / self.total_input_bytes as f64) * 100.0)
    }

    pub fn average_speed_factor(&self) -> Option<f64> {
        if self.total_media_duration_secs <= 0.0 || self.total_encode_duration_secs <= 0.01 {
            return None;
        }
        Some(self.total_media_duration_secs / self.total_encode_duration_secs)
    }
}

/// Persistent encode history store backed by a JSON file under the app data directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EncodeHistoryStore {
    pub entries: Vec<EncodeHistoryEntry>,
    /// Preserved monthly totals folded from pruned entries (never lost on retention pruning).
    #[serde(default)]
    pub monthly_rollups: Vec<MonthlyRollup>,
    /// Active encodes persisted on start so unexpected crashes are recovered as `Interrupted`.
    #[serde(default)]
    pub in_progress_entries: Vec<EncodeHistoryEntry>,
    /// Whether the previous application session exited cleanly (`true` on clean shutdown).
    #[serde(default = "crate::default_true")]
    pub last_session_ended_cleanly: bool,
    /// Number of unexpected/unclean app exits observed across sessions.
    #[serde(default)]
    pub unexpected_exits: usize,
}

impl EncodeHistoryStore {
    pub const MAX_ENTRIES: usize = 2_000;

    pub fn default_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.data_local_dir().join("encode_history.json"))
    }

    pub fn load() -> Self {
        Self::default_path()
            .and_then(|p| Self::load_from(&p).ok())
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let encoded = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        crate::settings::atomic_write_string(path, &encoded)
    }

    pub fn record(&mut self, entry: EncodeHistoryEntry) {
        self.entries.insert(0, entry);
        if self.entries.len() > Self::MAX_ENTRIES {
            self.entries.truncate(Self::MAX_ENTRIES);
        }
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.monthly_rollups.clear();
        self.in_progress_entries.clear();
        self.unexpected_exits = 0;
    }

    /// Persists a newly started encode so that if the process crashes or is killed mid-encode,
    /// the next startup recovers it as `EncodeOutcome::Interrupted`.
    pub fn begin_encode(&mut self, entry: EncodeHistoryEntry) -> Uuid {
        let id = entry.id;
        self.in_progress_entries.retain(|e| e.id != id);
        self.in_progress_entries.push(entry);
        id
    }

    /// Completes a previously started encode, moving it from `in_progress_entries` into `entries`.
    /// A missing `group_name` is carried over from the pending entry, because the item may have
    /// left its group while it was encoding.
    pub fn complete_encode(&mut self, pending_id: Uuid, mut final_entry: EncodeHistoryEntry) {
        if final_entry.group_name.is_none() {
            final_entry.group_name = self
                .in_progress_entries
                .iter()
                .find(|e| e.id == pending_id)
                .and_then(|e| e.group_name.clone());
        }
        self.in_progress_entries.retain(|e| e.id != pending_id);
        self.record(final_entry);
    }

    /// Recovers any encodes left in `in_progress_entries` from a crashed previous session,
    /// marking them `EncodeOutcome::Interrupted`, and marks the new session as active (`ended_cleanly = false`).
    /// Returns the number of recovered interrupted encodes.
    pub fn recover_interrupted_on_startup(&mut self) -> usize {
        let pending = std::mem::take(&mut self.in_progress_entries);
        let recovered = pending.len();
        if !self.last_session_ended_cleanly || recovered > 0 {
            self.unexpected_exits = self.unexpected_exits.saturating_add(1);
        }
        for mut e in pending {
            e.outcome = EncodeOutcome::Interrupted;
            if e.error_message.is_none() {
                e.error_message = Some("Interrupted by unexpected app termination".to_string());
            }
            self.record(e);
        }
        self.last_session_ended_cleanly = false;
        recovered
    }

    /// Marks the current session as cleanly exited (called during graceful shutdown).
    pub fn mark_clean_exit(&mut self) {
        self.last_session_ended_cleanly = true;
    }

    /// Persists a relinked source path across matching history entries. Returns how many entries updated.
    pub fn relink_source_path(&mut self, old_path: &Path, new_path: &Path) -> usize {
        let mut updated = 0usize;
        for entry in &mut self.entries {
            if entry.source_path == old_path {
                entry.source_path = new_path.to_path_buf();
                updated += 1;
            }
            for sp in &mut entry.source_paths {
                if sp == old_path {
                    *sp = new_path.to_path_buf();
                }
            }
        }
        updated
    }

    /// Removes entries older than `retention_days` (0 = keep forever), folding pruned entries into
    /// `monthly_rollups` so lifetime totals remain intact. Returns number of pruned entries.
    pub fn prune_by_retention_days(&mut self, retention_days: u32, now_utc: u64) -> usize {
        if retention_days == 0 {
            return 0;
        }
        let cutoff = now_utc.saturating_sub(retention_days as u64 * 86_400);
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut pruned_count = 0usize;
        let mut rollup_map: BTreeMap<String, MonthlyRollup> = self
            .monthly_rollups
            .drain(..)
            .map(|r| (r.month.clone(), r))
            .collect();
        for entry in self.entries.drain(..) {
            if entry.timestamp_utc >= cutoff {
                kept.push(entry);
            } else {
                let month = format_utc_timestamp(entry.timestamp_utc)
                    .get(..7)
                    .unwrap_or("Unknown")
                    .to_string();
                let rollup = rollup_map
                    .entry(month.clone())
                    .or_insert_with(|| MonthlyRollup {
                        month,
                        ..Default::default()
                    });
                rollup.fold_entry(&entry);
                pruned_count += 1;
            }
        }
        self.entries = kept;
        self.monthly_rollups = rollup_map.into_values().collect();
        pruned_count
    }

    /// Returns distinct machine/device labels present in this store.
    pub fn distinct_devices(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for e in &self.entries {
            let name = e
                .machine_name
                .clone()
                .or_else(|| e.device_id.clone())
                .unwrap_or_else(|| "This Machine".to_string());
            set.insert(name);
        }
        set.into_iter().collect()
    }

    pub fn statistics(&self) -> EncodeStatistics {
        self.statistics_filtered(StatisticsPeriod::AllTime, None)
    }

    pub fn statistics_filtered(
        &self,
        period: StatisticsPeriod,
        device_filter: Option<&str>,
    ) -> EncodeStatistics {
        let mut stats = EncodeStatistics::from_entries_filtered(
            &self.entries,
            period,
            device_filter,
            now_utc_secs(),
        );
        stats.unexpected_exits = self.unexpected_exits;
        // Fold preserved monthly rollups into All-Time unfiltered lifetime totals
        if period == StatisticsPeriod::AllTime && device_filter.is_none() {
            for r in &self.monthly_rollups {
                stats.total_jobs += r.total_jobs();
                stats.succeeded_jobs += r.succeeded_jobs;
                stats.failed_jobs += r.failed_jobs;
                stats.cancelled_jobs += r.cancelled_jobs;
                stats.interrupted_jobs += r.interrupted_jobs;
                stats.total_input_bytes = stats.total_input_bytes.saturating_add(r.total_input_bytes);
                stats.total_output_bytes = stats.total_output_bytes.saturating_add(r.total_output_bytes);
                stats.total_media_duration_secs += r.total_media_duration_secs;
                stats.total_encode_duration_secs += r.total_encode_duration_secs;
            }
        }
        stats
    }

    pub fn export_json(&self) -> String {
        let payload = serde_json::json!({
            "statistics": self.statistics(),
            "entries": self.entries,
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn export_csv(&self) -> String {
        self.export_csv_filtered(StatisticsPeriod::AllTime, None)
    }

    /// Exports per-encode CSV filtered by period & device with UTF-8 BOM for Excel compatibility.
    pub fn export_csv_filtered(
        &self,
        period: StatisticsPeriod,
        device_filter: Option<&str>,
    ) -> String {
        let cutoff = period.cutoff_utc(now_utc_secs());
        let mut out = String::from(
            "\u{FEFF}timestamp_utc,outcome,preset,source_path,output_path,input_bytes,output_bytes,media_duration_s,encode_duration_s,speed_x,error\n",
        );
        for e in self
            .entries
            .iter()
            .filter(|e| cutoff.is_none_or(|c| e.timestamp_utc >= c))
            .filter(|e| {
                device_filter.is_none_or(|dev| {
                    e.machine_name
                        .as_deref()
                        .or(e.device_id.as_deref())
                        .unwrap_or("This Machine")
                        == dev
                })
            })
        {
            let output_str = e
                .output_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let dur = e
                .media_duration_secs
                .map(|d| format!("{d:.2}"))
                .unwrap_or_default();
            let speed = e
                .speed_factor()
                .map(|s| format!("{s:.2}"))
                .unwrap_or_default();
            let err = e.error_message.as_deref().unwrap_or("");
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{:.2},{},{}\n",
                e.timestamp_utc,
                e.outcome.label(),
                csv_escape(&e.preset_name),
                csv_escape(&e.source_path.display().to_string()),
                csv_escape(&output_str),
                e.input_size_bytes,
                e.output_size_bytes,
                dur,
                e.encode_duration_secs,
                speed,
                csv_escape(err),
            ));
        }
        out
    }

    pub fn export_markdown_report(&self) -> String {
        self.export_markdown_report_filtered(StatisticsPeriod::AllTime, None)
    }

    pub fn export_markdown_report_filtered(
        &self,
        period: StatisticsPeriod,
        device_filter: Option<&str>,
    ) -> String {
        let stats = self.statistics_filtered(period, device_filter);
        let mut md = format!(
            "# Aagedal Media Converter — Encode Statistics Report ({}{})\n\n",
            period.label(),
            device_filter
                .map(|d| format!(" · {d}"))
                .unwrap_or_default()
        );
        md.push_str(&format!(
            "- **Total Encodes**: {} ({} succeeded, {} failed, {} cancelled)\n",
            stats.total_jobs, stats.succeeded_jobs, stats.failed_jobs, stats.cancelled_jobs
        ));
        md.push_str(&format!(
            "- **Total Input**: {}\n",
            format_bytes(stats.total_input_bytes)
        ));
        md.push_str(&format!(
            "- **Total Output**: {}\n",
            format_bytes(stats.total_output_bytes)
        ));
        let saved = stats.net_bytes_saved();
        let pct = stats
            .savings_percent()
            .map(|p| format!(" ({p:.1}%)"))
            .unwrap_or_default();
        if saved >= 0 {
            md.push_str(&format!(
                "- **Space Saved**: {}{pct}\n",
                format_bytes(saved as u64)
            ));
        } else {
            md.push_str(&format!(
                "- **Net Size Growth**: +{}{pct}\n",
                format_bytes((-saved) as u64)
            ));
        }
        md.push_str(&format!(
            "- **Total Media Encoded**: {}\n",
            format_duration(stats.total_media_duration_secs)
        ));
        md.push_str(&format!(
            "- **Total Encode Time**: {}\n",
            format_duration(stats.total_encode_duration_secs)
        ));
        if let Some(speed) = stats.average_speed_factor() {
            md.push_str(&format!("- **Average Speed**: {speed:.2}x realtime\n"));
        }

        if !stats.by_preset.is_empty() {
            md.push_str("\n## Breakdown by Preset\n\n");
            md.push_str("| Preset | Files | Input | Output |\n| --- | ---: | ---: | ---: |\n");
            for row in &stats.by_preset {
                md.push_str(&format!(
                    "| {} | {} | {} | {} |\n",
                    row.preset_name,
                    row.count,
                    format_bytes(row.input_bytes),
                    format_bytes(row.output_bytes)
                ));
            }
        }
        md
    }

    /// Exports long-format summary statistics CSV (`section,key,value,completed,failed,other`)
    /// matching Swift `EncodeStatisticsExport.summaryCSV`, with RFC 4180 + formula-injection safety.
    pub fn export_summary_csv(&self) -> String {
        self.export_summary_csv_filtered(StatisticsPeriod::AllTime, None)
    }

    pub fn export_summary_csv_filtered(
        &self,
        period: StatisticsPeriod,
        device_filter: Option<&str>,
    ) -> String {
        let stats = self.statistics_filtered(period, device_filter);
        let mut out = String::from("\u{FEFF}section,key,value,completed,failed,other\r\n");
        let mut add = |section: &str, key: &str, val: &str| {
            out.push_str(&format!(
                "{},{},{},,,\r\n",
                csv_escape(section),
                csv_escape(key),
                csv_escape(val)
            ));
        };
        add("report", "generated_at", &format_utc_timestamp(now_utc_secs()));
        add("report", "period", period.label());
        if let Some(dev) = device_filter {
            add("report", "device", dev);
        }
        add("overview", "encodes", &stats.total_jobs.to_string());
        add("overview", "succeeded", &stats.succeeded_jobs.to_string());
        add("overview", "failed", &stats.failed_jobs.to_string());
        add("overview", "cancelled", &stats.cancelled_jobs.to_string());
        add("overview", "interrupted", &stats.interrupted_jobs.to_string());
        add(
            "overview",
            "media_seconds_encoded",
            &format!("{:.3}", stats.total_media_duration_secs),
        );
        add(
            "overview",
            "encode_seconds",
            &format!("{:.3}", stats.total_encode_duration_secs),
        );
        add(
            "overview",
            "average_speed",
            &stats
                .average_speed_factor()
                .map(|s| format!("{s:.3}"))
                .unwrap_or_default(),
        );
        add("overview", "source_bytes", &stats.total_input_bytes.to_string());
        add("overview", "output_bytes", &stats.total_output_bytes.to_string());
        add("overview", "net_bytes_saved", &stats.net_bytes_saved().to_string());

        for row in &stats.by_preset {
            add("preset", &row.preset_name, &row.count.to_string());
        }
        for row in &stats.by_video_codec {
            add("video_codec", &row.label, &row.count.to_string());
        }
        for row in &stats.by_container {
            add("container", &row.label, &row.count.to_string());
        }
        for row in &stats.by_resolution {
            add("resolution", &row.label, &row.count.to_string());
        }
        for row in &stats.by_device {
            add("device", &row.label, &row.count.to_string());
        }
        for b in &stats.timeline {
            out.push_str(&format!(
                "timeline,{},{},{},{},{}\r\n",
                csv_escape(&b.label),
                b.total(),
                b.succeeded,
                b.failed,
                b.other
            ));
        }
        out
    }

    /// Generates a self-contained printable HTML/SVG encode statistics report (printable directly
    /// to PDF from any browser on Linux/macOS, porting Swift `EncodeStatisticsPDF.swift`).
    pub fn export_report_html(&self) -> String {
        self.export_report_html_filtered(StatisticsPeriod::AllTime, None)
    }

    pub fn export_report_html_filtered(
        &self,
        period: StatisticsPeriod,
        device_filter: Option<&str>,
    ) -> String {
        let stats = self.statistics_filtered(period, device_filter);
        let generated = format_utc_timestamp(now_utc_secs());
        let saved = stats.net_bytes_saved();
        let saved_str = if saved >= 0 {
            format_bytes(saved as u64)
        } else {
            format!("+{}", format_bytes((-saved) as u64))
        };
        let speed_str = stats
            .average_speed_factor()
            .map(|s| format!("{s:.2}x"))
            .unwrap_or_else(|| "—".to_string());

        let max_count = stats.by_preset.iter().map(|r| r.count).max().unwrap_or(1).max(1);
        let chart_h = (stats.by_preset.len().max(1) * 32 + 16) as u32;
        let mut svg_bars = String::new();
        for (idx, row) in stats.by_preset.iter().enumerate() {
            let y = 10 + idx * 32;
            let bar_w = ((row.count as f64 / max_count as f64) * 360.0).max(4.0);
            let name = html_escape(&row.preset_name);
            svg_bars.push_str(&format!(
                "<text x=\"8\" y=\"{}\" class=\"svg-lbl\" font-size=\"12\">{name}</text>\
                 <rect x=\"180\" y=\"{}\" width=\"{bar_w:.1}\" height=\"18\" rx=\"4\" fill=\"#38bdf8\"/>\
                 <text x=\"{}\" y=\"{}\" class=\"svg-val\" font-size=\"12\">{} ({})</text>",
                y + 14,
                y,
                188.0 + bar_w,
                y + 14,
                row.count,
                format_bytes(row.output_bytes)
            ));
        }

        let mut table_rows = String::new();
        for row in &stats.by_preset {
            table_rows.push_str(&format!(
                "<tr><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                html_escape(&row.preset_name),
                row.count,
                format_bytes(row.input_bytes),
                format_bytes(row.output_bytes)
            ));
        }

        let cat_table = |title: &str, rows: &[CategoryStatsRow]| -> String {
            if rows.is_empty() {
                return String::new();
            }
            let body: String = rows
                .iter()
                .take(12)
                .map(|r| {
                    format!(
                        "<tr><td>{}</td><td class=\"num\">{}</td></tr>",
                        html_escape(&r.label),
                        r.count
                    )
                })
                .collect();
            format!(
                "<section><h2>{title}</h2><table><thead><tr><th>Name</th><th class=\"num\">Encodes</th></tr></thead><tbody>{body}</tbody></table></section>"
            )
        };
        let extra_sections = format!(
            "{}{}{}{}",
            cat_table("Top Source Codecs", &stats.by_video_codec),
            cat_table("Top Containers", &stats.by_container),
            cat_table("Top Resolutions", &stats.by_resolution),
            cat_table("Encodes By Machine", &stats.by_device),
        );
        let filter_desc = match device_filter {
            Some(d) => format!("Period: {} · Device: {}", period.label(), html_escape(d)),
            None => format!("Period: {}", period.label()),
        };

        format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <title>Aagedal Media Converter — Encode Statistics</title>\
             <style>\
             @page{{size:A4;margin:14mm;}}\
             body{{font-family:system-ui,-apple-system,sans-serif;background:#0f172a;color:#e2e8f0;margin:24px;}}\
             .svg-lbl{{fill:#cbd5e1;}} .svg-val{{fill:#f8fafc;}}\
             section{{break-inside:avoid;margin-top:18px;}}\
             @media print{{body{{background:#fff;color:#0f172a;margin:0;}}.card{{border:1px solid #cbd5e1;background:#f8fafc;}}.svg-lbl{{fill:#334155;}}.svg-val{{fill:#0f172a;}}th,td{{border-bottom-color:#cbd5e1;}}}}\
             .grid{{display:grid;grid-template-columns:repeat(4,minmax(140px,1fr));gap:12px;margin:16px 0;}}\
             .card{{background:#1e293b;border-radius:8px;padding:12px 14px;break-inside:avoid;}}\
             .k{{font-size:12px;color:#94a3b8;}}.v{{font-size:20px;font-weight:700;margin-top:4px;}}\
             table{{width:100%;border-collapse:collapse;margin-top:12px;}}\
             th,td{{padding:7px 10px;border-bottom:1px solid #334155;text-align:left;}}\
             .num{{text-align:right;font-variant-numeric:tabular-nums;}}\
             </style></head><body>\
             <h1>Aagedal Media Converter — Encode Statistics</h1>\
             <p class=\"k\">Generated {generated} UTC · {filter_desc}</p>\
             <div class=\"grid\">\
               <div class=\"card\"><div class=\"k\">Total Encodes</div><div class=\"v\">{} ({} ok / {} fail / {} int)</div></div>\
               <div class=\"card\"><div class=\"k\">Space Saved</div><div class=\"v\">{saved_str}</div></div>\
               <div class=\"card\"><div class=\"k\">Media Encoded</div><div class=\"v\">{}</div></div>\
               <div class=\"card\"><div class=\"k\">Avg Speed</div><div class=\"v\">{speed_str}</div></div>\
             </div>\
             <section><h2>Presets</h2>\
             <svg width=\"100%\" viewBox=\"0 0 680 {chart_h}\" xmlns=\"http://www.w3.org/2000/svg\">{svg_bars}</svg>\
             <table><thead><tr><th>Preset</th><th class=\"num\">Files</th><th class=\"num\">Input</th><th class=\"num\">Output</th></tr></thead>\
             <tbody>{table_rows}</tbody></table></section>\
             {extra_sections}\
             </body></html>",
            stats.total_jobs,
            stats.succeeded_jobs,
            stats.failed_jobs,
            stats.interrupted_jobs,
            format_duration(stats.total_media_duration_secs),
        )
    }
}

/// Serializable queue item snapshot for Last Session restore (ported from Swift `LastSessionStore.swift`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedQueueItem {
    pub source_path: PathBuf,
    pub custom_output_stem: Option<String>,
    pub preset_override: Option<ExportPreset>,
    pub trim_start: Option<f64>,
    pub trim_end: Option<f64>,
    pub crop: Option<CropRect>,
    pub adjustments: Option<MediaAdjustments>,
    #[serde(default)]
    pub audio_routing: Option<crate::audio_routing::AudioRoutingConfig>,
    #[serde(default)]
    pub subtitle_routing: Option<crate::subtitle_routing::SubtitleRoutingConfig>,
    #[serde(default)]
    pub loudness_override: Option<crate::loudness::LoudnessConfig>,
    #[serde(default)]
    pub metadata_edits: Option<crate::metadata_edit::MetadataEdits>,
    pub comment: Option<String>,
    #[serde(default)]
    pub include_date_tag: bool,
    #[serde(default)]
    pub subtitle: Option<crate::subtitles::SubtitleAttachment>,
    #[serde(default)]
    pub image_sequence: Option<crate::cinema::ImageSequenceImport>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub auto_analytics: bool,
    #[serde(default)]
    pub auto_transcribe: bool,
    #[serde(default)]
    pub embed_subtitles: bool,
    #[serde(default)]
    pub auto_upload: bool,
    #[serde(default)]
    pub upload_source_file: bool,
    #[serde(default)]
    pub waveform_video_enabled: bool,
    #[serde(default)]
    pub waveform_background_image: Option<PathBuf>,
    #[serde(default)]
    pub dcp_metadata: Option<crate::cinema::DcpItemMetadata>,
    #[serde(default)]
    pub imf_metadata: Option<crate::cinema::ImfItemMetadata>,
    #[serde(default)]
    pub recursive_generations: Option<u32>,
    #[serde(default)]
    pub selected_audio_stream_index: Option<usize>,
    #[serde(default)]
    pub selected_bitmap_subtitle_stream_index: Option<usize>,
    #[serde(default)]
    pub subtitle_method: crate::subtitles::SubtitleConversionMethod,
}

impl SavedQueueItem {
    pub fn from_queue_item(item: &QueueItem) -> Self {
        Self {
            source_path: item.source_path.clone(),
            custom_output_stem: item.custom_output_stem.clone(),
            preset_override: item.preset_override,
            trim_start: item.trim.start,
            trim_end: item.trim.end,
            crop: item.crop.clone(),
            adjustments: item.adjustments.clone(),
            audio_routing: item.audio_routing.clone(),
            subtitle_routing: item.subtitle_routing.clone(),
            loudness_override: item.loudness_override.clone(),
            metadata_edits: item.metadata_edits.clone(),
            comment: item.comment.clone(),
            include_date_tag: item.include_date_tag,
            subtitle: item.subtitle.clone(),
            image_sequence: item.image_sequence.clone(),
            source_url: item.source_url.clone(),
            auto_analytics: item.auto_analytics,
            auto_transcribe: item.auto_transcribe,
            embed_subtitles: item.embed_subtitles,
            auto_upload: item.auto_upload,
            upload_source_file: item.upload_source_file,
            waveform_video_enabled: item.waveform_video_enabled,
            waveform_background_image: item.waveform_background_image.clone(),
            dcp_metadata: item.dcp_metadata.clone(),
            imf_metadata: item.imf_metadata.clone(),
            recursive_generations: item.recursive_generations,
            selected_audio_stream_index: item.selected_audio_stream_index,
            selected_bitmap_subtitle_stream_index: item.selected_bitmap_subtitle_stream_index,
            subtitle_method: item.subtitle_method,
        }
    }

    /// Compact human-readable recipe lines matching Swift `EncodeRecipe.summaryLines`.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(p) = self.preset_override {
            lines.push(format!("Preset: {}", p.display_name()));
        }
        if self.trim_start.is_some() || self.trim_end.is_some() {
            let s = self.trim_start.map(format_duration).unwrap_or_else(|| "00:00".into());
            let e = self.trim_end.map(format_duration).unwrap_or_else(|| "End".into());
            lines.push(format!("Trim: {s} → {e}"));
        }
        if self.crop.as_ref().is_some_and(|c| !c.is_full_frame()) {
            lines.push("Cropped".to_string());
        }
        if self
            .adjustments
            .as_ref()
            .is_some_and(|a| *a != MediaAdjustments::default())
        {
            lines.push("Adjustments".to_string());
        }
        if self.audio_routing.as_ref().is_some_and(|r| r.is_custom()) {
            lines.push("Audio routing".to_string());
        }
        if let Some(badge) = self
            .subtitle_routing
            .as_ref()
            .and_then(|r| r.short_badge())
        {
            lines.push(badge);
        }
        if let Some(c) = self.comment.as_deref().filter(|s| !s.trim().is_empty()) {
            lines.push(format!("Comment: {}", c.trim()));
        }
        if self.auto_transcribe {
            lines.push(if self.embed_subtitles { "Auto SRT + Embed" } else { "Auto SRT" }.into());
        }
        if self.auto_analytics {
            lines.push("Auto Analytics".into());
        }
        if self.auto_upload {
            lines.push(if self.upload_source_file { "Upload Source" } else { "Auto Upload" }.into());
        }
        lines
    }

    pub fn into_queue_item(self) -> QueueItem {
        let mut item = QueueItem::new(self.source_path);
        item.custom_output_stem = self.custom_output_stem;
        item.preset_override = self.preset_override;
        item.trim = TrimPlan {
            start: self.trim_start,
            end: self.trim_end,
        };
        item.crop = self.crop;
        item.adjustments = self.adjustments;
        item.audio_routing = self.audio_routing;
        item.subtitle_routing = self.subtitle_routing;
        item.loudness_override = self.loudness_override;
        item.metadata_edits = self.metadata_edits;
        item.comment = self.comment;
        item.include_date_tag = self.include_date_tag;
        item.subtitle = self.subtitle;
        item.image_sequence = self.image_sequence;
        item.source_url = self.source_url;
        item.auto_analytics = self.auto_analytics;
        item.auto_transcribe = self.auto_transcribe;
        item.embed_subtitles = self.embed_subtitles;
        item.auto_upload = self.auto_upload;
        item.upload_source_file = self.upload_source_file;
        item.waveform_video_enabled = self.waveform_video_enabled;
        item.waveform_background_image = self.waveform_background_image;
        item.dcp_metadata = self.dcp_metadata;
        item.imf_metadata = self.imf_metadata;
        item.recursive_generations = self.recursive_generations;
        item.selected_audio_stream_index = self.selected_audio_stream_index;
        item.selected_bitmap_subtitle_stream_index = self.selected_bitmap_subtitle_stream_index;
        item.subtitle_method = self.subtitle_method;
        item.status = ConversionStatus::Waiting;
        item
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedHistoryDevice {
    pub device_id: String,
    pub machine_name: String,
    pub entry_count: usize,
    pub updated_at_utc: u64,
    pub is_local: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncedHistoryFile {
    device_id: String,
    machine_name: String,
    updated_at_utc: u64,
    entries: Vec<EncodeHistoryEntry>,
}

/// Returns a stable per-machine device identifier + display hostname for Encode History Sync.
pub fn local_history_device_identity() -> (String, String) {
    let hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "this-machine".to_string());

    let raw_id = fs::read_to_string("/etc/machine-id")
        .or_else(|_| fs::read_to_string("/var/lib/dbus/machine-id"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{hostname}:{}", std::env::var("USER").unwrap_or_default()));

    let full_hex = crate::av2_audio::sha256_hex(
        format!("AagedalMediaConverter.history:{raw_id}").as_bytes(),
    );
    let id_hex = full_hex[..32.min(full_hex.len())].to_string();
    (id_hex, hostname)
}

impl EncodeHistoryStore {
    /// Syncs this machine's encode history to `<sync_folder>/History/<device_id>.json`
    /// without ever modifying another machine's file, and returns `(merged_entries, devices)`.
    pub fn sync_with_folder(
        &self,
        sync_folder: &Path,
        device_id: &str,
        machine_name: &str,
    ) -> std::io::Result<(Vec<EncodeHistoryEntry>, Vec<SyncedHistoryDevice>)> {
        let hist_dir = sync_folder.join("History");
        fs::create_dir_all(&hist_dir)?;
        let safe_id: String = device_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let safe_id = if safe_id.is_empty() {
            "local".to_string()
        } else {
            safe_id
        };

        let mut local_entries = self.entries.clone();
        for e in &mut local_entries {
            if e.device_id.is_none() {
                e.device_id = Some(safe_id.clone());
            }
            if e.machine_name.is_none() {
                e.machine_name = Some(machine_name.to_string());
            }
        }
        let now = now_utc_secs();
        let local_file = SyncedHistoryFile {
            device_id: safe_id.clone(),
            machine_name: machine_name.to_string(),
            updated_at_utc: now,
            entries: local_entries.clone(),
        };
        let local_path = hist_dir.join(format!("{safe_id}.json"));
        let encoded = serde_json::to_string_pretty(&local_file)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        crate::settings::atomic_write_string(&local_path, &encoded)?;

        let mut devices = vec![SyncedHistoryDevice {
            device_id: safe_id.clone(),
            machine_name: machine_name.to_string(),
            entry_count: local_entries.len(),
            updated_at_utc: now,
            is_local: true,
        }];
        let mut merged = local_entries;
        let mut seen_ids: std::collections::HashSet<Uuid> =
            merged.iter().map(|e| e.id).collect();

        if let Ok(read_dir) = fs::read_dir(&hist_dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if stem == safe_id || stem.is_empty() {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&path)
                    && let Ok(mut remote) = serde_json::from_str::<SyncedHistoryFile>(&raw)
                {
                    devices.push(SyncedHistoryDevice {
                        device_id: remote.device_id.clone(),
                        machine_name: remote.machine_name.clone(),
                        entry_count: remote.entries.len(),
                        updated_at_utc: remote.updated_at_utc,
                        is_local: false,
                    });
                    for mut e in remote.entries.drain(..) {
                        if seen_ids.insert(e.id) {
                            if e.device_id.is_none() {
                                e.device_id = Some(remote.device_id.clone());
                            }
                            if e.machine_name.is_none() {
                                e.machine_name = Some(remote.machine_name.clone());
                            }
                            merged.push(e);
                        }
                    }
                }
            }
        }

        merged.sort_by_key(|a| std::cmp::Reverse(a.timestamp_utc));
        Ok((merged, devices))
    }

    /// Removes a stale remote machine's history file from `<sync_folder>/History/`.
    pub fn remove_synced_device(sync_folder: &Path, device_id: &str) -> std::io::Result<bool> {
        let safe_id: String = device_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_id.is_empty() {
            return Ok(false);
        }
        let path = sync_folder.join("History").join(format!("{safe_id}.json"));
        if path.is_file() {
            fs::remove_file(path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedEncodingGroup {
    pub name: String,
    #[serde(default)]
    pub output_name: Option<String>,
    pub preset: Option<ExportPreset>,
    pub concat_enabled: bool,
    pub sequential_naming_enabled: bool,
    pub upload_enabled: bool,
    #[serde(default)]
    pub transcription_enabled: bool,
    #[serde(default)]
    pub analytics_enabled: bool,
    pub items: Vec<SavedQueueItem>,
}

impl SavedEncodingGroup {
    pub fn from_group(group: &crate::group::EncodingGroup) -> Self {
        Self {
            name: group.name.clone(),
            output_name: group.output_name.clone(),
            preset: group.preset,
            concat_enabled: group.concat_enabled,
            sequential_naming_enabled: group.sequential_naming_enabled,
            upload_enabled: group.upload_enabled,
            transcription_enabled: group.transcription_enabled,
            analytics_enabled: group.analytics_enabled,
            items: group.items.iter().map(SavedQueueItem::from_queue_item).collect(),
        }
    }

    /// The group with only the clips whose source files still exist, or `None` if none do.
    pub fn with_existing_items(&self) -> Option<Self> {
        let items: Vec<SavedQueueItem> = self
            .items
            .iter()
            .filter(|item| item.source_path.exists())
            .cloned()
            .collect();
        (!items.is_empty()).then(|| Self {
            items,
            ..self.clone()
        })
    }

    pub fn into_group(self) -> crate::group::EncodingGroup {
        let items = self
            .items
            .into_iter()
            .map(SavedQueueItem::into_queue_item)
            .collect();
        let mut g = crate::group::EncodingGroup::new(self.name, items);
        g.output_name = self.output_name;
        g.preset = self.preset;
        g.concat_enabled = self.concat_enabled;
        g.sequential_naming_enabled = self.sequential_naming_enabled;
        g.upload_enabled = self.upload_enabled;
        g.transcription_enabled = self.transcription_enabled;
        g.analytics_enabled = self.analytics_enabled;
        g
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LastSessionSnapshot {
    pub saved_at_utc: u64,
    pub selected_preset: Option<ExportPreset>,
    pub items: Vec<SavedQueueItem>,
    #[serde(default)]
    pub groups: Vec<SavedEncodingGroup>,
    /// Where the clips and groups sat in the queue. Older snapshots have none; the app then
    /// shows the groups first, as it used to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<crate::queue_order::SavedQueueSlot>,
    /// Dropped files still waiting for their P2 clips to be prepared when the session was
    /// saved. Watch-folder files among them aren't picked up again, so a restore adds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_imports: Vec<PathBuf>,
}

impl LastSessionSnapshot {
    pub fn default_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "aagedal", "AagedalMediaConverter")
            .map(|dirs| dirs.data_local_dir().join("last_session.json"))
    }

    pub fn from_queue(selected_preset: ExportPreset, items: &[QueueItem]) -> Self {
        Self::from_queue_and_groups(selected_preset, items, &[])
    }

    pub fn from_queue_and_groups(
        selected_preset: ExportPreset,
        items: &[QueueItem],
        groups: &[crate::group::EncodingGroup],
    ) -> Self {
        Self {
            saved_at_utc: now_utc_secs(),
            selected_preset: Some(selected_preset),
            items: items.iter().map(SavedQueueItem::from_queue_item).collect(),
            groups: groups.iter().map(SavedEncodingGroup::from_group).collect(),
            order: Vec::new(),
            pending_imports: Vec::new(),
        }
    }

    /// Records dropped files still waiting to be prepared (see `pending_imports`).
    pub fn with_pending_imports(mut self, paths: Vec<PathBuf>) -> Self {
        self.pending_imports = paths;
        self
    }

    /// The waiting dropped files (see `pending_imports`) that still exist.
    pub fn existing_pending_imports(&self) -> Vec<PathBuf> {
        self.pending_imports.iter().filter(|p| p.exists()).cloned().collect()
    }

    /// Records the queue order, as rows of `items` and `groups` given to
    /// `from_queue_and_groups`.
    pub fn with_order(
        mut self,
        order: &[crate::queue_order::QueueEntry],
        items: &[QueueItem],
        groups: &[crate::group::EncodingGroup],
    ) -> Self {
        let item_ids: Vec<_> = items.iter().map(|i| i.id).collect();
        let group_ids: Vec<_> = groups.iter().map(|g| g.id).collect();
        self.order = crate::queue_order::saved_queue_slots(order, &item_ids, &group_ids);
        self
    }

    pub fn load() -> Option<Self> {
        let path = Self::default_path()?;
        Self::load_from(&path).ok()
    }

    pub fn load_from(path: &Path) -> std::io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let encoded = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        crate::settings::atomic_write_string(path, &encoded)
    }

    /// Returns only items whose source file still exists on disk.
    pub fn existing_items(&self) -> Vec<SavedQueueItem> {
        self.items
            .iter()
            .filter(|item| item.source_path.exists())
            .cloned()
            .collect()
    }

    /// Returns groups filtered to child items whose source files still exist on disk.
    pub fn existing_groups(&self) -> Vec<SavedEncodingGroup> {
        self.groups
            .iter()
            .filter_map(SavedEncodingGroup::with_existing_items)
            .collect()
    }

    pub fn clear_saved() {
        if let Some(path) = Self::default_path() {
            let _ = fs::remove_file(path);
        }
    }

    /// Total number of individual clips across standalone items and encoding groups.
    pub fn total_clip_count(&self) -> usize {
        self.items.len() + self.groups.iter().map(|g| g.items.len()).sum::<usize>()
    }

    /// Total number of still-existing clips across standalone items and groups.
    pub fn existing_clip_count(&self) -> usize {
        self.existing_items().len()
            + self
                .existing_groups()
                .iter()
                .map(|g| g.items.len())
                .sum::<usize>()
    }
}

/// Given a set of missing file paths and a single newly located file path, finds any sibling
/// missing files that now exist in the same parent folder (ported from Swift `HistoryRelinker`).
pub fn relink_sibling_paths(missing_paths: &[PathBuf], located_path: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Some(new_dir) = located_path.parent() else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for missing in missing_paths {
        if let Some(name) = missing.file_name() {
            let candidate = new_dir.join(name);
            if candidate.exists() {
                matches.push((missing.clone(), candidate));
            }
        }
    }
    matches
}

pub fn now_utc_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Formats a UTC unix timestamp as `YYYY-MM-DD HH:MM`.
pub fn format_utc_timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hours = rem / 3600;
    let mins = (rem % 3600) / 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hours:02}:{mins:02}")
}

/// RFC 4180 CSV escaping with spreadsheet formula-injection protection (`=+-@\t\r`).
fn csv_escape(value: &str) -> String {
    let mut text = value.to_string();
    if let Some(first) = text.chars().next()
        && matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r')
        && text.parse::<f64>().is_err()
    {
        text.insert(0, '\'');
    }
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_statistics_and_exports_csv_and_markdown() {
        let mut store = EncodeHistoryStore::default();
        store.record(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: 1_760_000_000,
            source_path: PathBuf::from("/media/a.mov"),
            output_path: Some(PathBuf::from("/out/a_h264.mp4")),
            preset_name: "H.264".into(),
            outcome: EncodeOutcome::Succeeded,
            input_size_bytes: 100_000_000,
            output_size_bytes: 25_000_000,
            media_duration_secs: Some(60.0),
            encode_duration_secs: 15.0,
            error_message: None,
            device_id: None,
            machine_name: None,
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        });
        store.record(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: 1_760_000_100,
            source_path: PathBuf::from("/media/b.mov"),
            output_path: None,
            preset_name: "ProRes".into(),
            outcome: EncodeOutcome::Failed,
            input_size_bytes: 50_000_000,
            output_size_bytes: 0,
            media_duration_secs: Some(30.0),
            encode_duration_secs: 2.0,
            error_message: Some("Disk full".into()),
            device_id: None,
            machine_name: None,
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        });

        let stats = store.statistics();
        assert_eq!(stats.total_jobs, 2);
        assert_eq!(stats.succeeded_jobs, 1);
        assert_eq!(stats.failed_jobs, 1);
        assert_eq!(stats.net_bytes_saved(), 75_000_000);
        assert!((stats.savings_percent().unwrap() - 75.0).abs() < 0.01);
        assert!((stats.average_speed_factor().unwrap() - 4.0).abs() < 0.01);
        assert_eq!(stats.by_preset.len(), 1);

        let csv = store.export_csv();
        assert!(csv.contains("H.264"));
        assert!(csv.contains("Disk full"));
        let summary_csv = store.export_summary_csv();
        assert!(summary_csv.contains("overview,encodes,2"));
        assert!(summary_csv.contains("preset,H.264,1"));
        assert_eq!(csv_escape("=CMD()"), "'=CMD()");
        assert_eq!(csv_escape("-42.5"), "-42.5");
        let html = store.export_report_html();
        assert!(html.contains("<svg"));
        assert!(html.contains("H.264"));
        let md = store.export_markdown_report();
        assert!(md.contains("Space Saved"));
        assert!(md.contains("4.00x realtime"));
    }

    #[test]
    fn round_trips_last_session_snapshot_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut item = QueueItem::new(PathBuf::from("/tmp/clip.mp4"));
        item.preset_override = Some(ExportPreset::ProRes);
        item.trim = TrimPlan {
            start: Some(1.5),
            end: Some(8.0),
        };
        item.comment = Some("Director cut".into());

        let snap = LastSessionSnapshot::from_queue(ExportPreset::H264, &[item]);
        snap.save_to(&path).unwrap();
        let loaded = LastSessionSnapshot::load_from(&path).unwrap();
        assert_eq!(loaded.selected_preset, Some(ExportPreset::H264));
        assert_eq!(loaded.items.len(), 1);
        let restored = loaded.items[0].clone().into_queue_item();
        assert_eq!(restored.preset_override, Some(ExportPreset::ProRes));
        assert_eq!(restored.trim.start, Some(1.5));
        assert_eq!(restored.comment.as_deref(), Some("Director cut"));
    }

    #[test]
    fn syncs_per_machine_history_without_modifying_remote_files() {
        let dir = tempfile::tempdir().unwrap();
        let hist_dir = dir.path().join("History");
        fs::create_dir_all(&hist_dir).unwrap();

        let remote_entry = EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: 1_760_000_500,
            source_path: PathBuf::from("/remote/a.mov"),
            output_path: Some(PathBuf::from("/remote/a_h264.mp4")),
            preset_name: "H.264".into(),
            outcome: EncodeOutcome::Succeeded,
            input_size_bytes: 1000,
            output_size_bytes: 500,
            media_duration_secs: Some(10.0),
            encode_duration_secs: 2.0,
            error_message: None,
            device_id: Some("remote-mac".into()),
            machine_name: Some("Studio Mac".into()),
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        };
        let remote_json = serde_json::to_string_pretty(&serde_json::json!({
            "device_id": "remote-mac",
            "machine_name": "Studio Mac",
            "updated_at_utc": 1_760_000_500u64,
            "entries": [remote_entry],
        }))
        .unwrap();
        let remote_path = hist_dir.join("remote-mac.json");
        fs::write(&remote_path, &remote_json).unwrap();

        let mut local_store = EncodeHistoryStore::default();
        local_store.record(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: 1_760_000_200,
            source_path: PathBuf::from("/local/b.mov"),
            output_path: Some(PathBuf::from("/local/b_prores.mov")),
            preset_name: "ProRes".into(),
            outcome: EncodeOutcome::Succeeded,
            input_size_bytes: 2000,
            output_size_bytes: 1500,
            media_duration_secs: Some(20.0),
            encode_duration_secs: 4.0,
            error_message: None,
            device_id: None,
            machine_name: None,
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        });

        let (merged, devices) = local_store
            .sync_with_folder(dir.path(), "local-linux", "Workstation")
            .unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(devices.len(), 2);
        // Newest entry first (remote @ 500 > local @ 200)
        assert_eq!(merged[0].machine_name.as_deref(), Some("Studio Mac"));
        assert_eq!(merged[1].machine_name.as_deref(), Some("Workstation"));
        // Remote file bytes untouched
        assert_eq!(fs::read_to_string(&remote_path).unwrap(), remote_json);
        // Remove remote device works cleanly
        assert!(EncodeHistoryStore::remove_synced_device(dir.path(), "remote-mac").unwrap());
        assert!(!remote_path.exists());
    }

    #[test]
    fn last_session_snapshot_round_trips_encoding_groups() {
        let dir = tempfile::tempdir().unwrap();
        let clip_a = dir.path().join("clip_a.mp4");
        let clip_b = dir.path().join("clip_b.mp4");
        fs::write(&clip_a, b"a").unwrap();
        fs::write(&clip_b, b"b").unwrap();

        let mut grp = crate::group::EncodingGroup::new(
            "Roll A",
            vec![QueueItem::new(clip_a.clone()), QueueItem::new(clip_b.clone())],
        );
        grp.preset = Some(ExportPreset::ProRes);
        grp.concat_enabled = true;

        let snap = LastSessionSnapshot::from_queue_and_groups(ExportPreset::H265, &[], &[grp]);
        let snap_path = dir.path().join("last_session.json");
        snap.save_to(&snap_path).unwrap();

        let loaded = LastSessionSnapshot::load_from(&snap_path).unwrap();
        let restored = loaded.existing_groups();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].name, "Roll A");
        assert_eq!(restored[0].preset, Some(ExportPreset::ProRes));
        assert!(restored[0].concat_enabled);
        assert_eq!(restored[0].items.len(), 2);
        // No order was recorded, so none is written.
        assert!(loaded.order.is_empty());
        assert!(!fs::read_to_string(&snap_path).unwrap().contains("\"order\""));
    }

    #[test]
    fn last_session_snapshot_keeps_the_queue_order() {
        use crate::queue_order::{QueueEntry, SavedQueueSlot};
        let dir = tempfile::tempdir().unwrap();
        let items = vec![
            QueueItem::new(dir.path().join("a.mov")),
            QueueItem::new(dir.path().join("b.mov")),
        ];
        let grp = crate::group::EncodingGroup::new(
            "Roll",
            vec![QueueItem::new(dir.path().join("c.mov"))],
        );
        let order = [
            QueueEntry::Item(items[1].id),
            QueueEntry::Group(grp.id),
            QueueEntry::Item(items[0].id),
        ];
        let groups = [grp];
        let snap = LastSessionSnapshot::from_queue_and_groups(ExportPreset::H264, &items, &groups)
            .with_order(&order, &items, &groups);
        let path = dir.path().join("last_session.json");
        snap.save_to(&path).unwrap();
        assert_eq!(
            LastSessionSnapshot::load_from(&path).unwrap().order,
            vec![
                SavedQueueSlot::Item(1),
                SavedQueueSlot::Group(0),
                SavedQueueSlot::Item(0),
            ]
        );
    }

    #[test]
    fn last_session_snapshot_keeps_p2_files_still_to_prepare() {
        let dir = tempfile::tempdir().unwrap();
        let card_file = dir.path().join("0001AB.MXF");
        std::fs::write(&card_file, b"x").unwrap();
        let gone = dir.path().join("0002AB.MXF");
        let snap = LastSessionSnapshot::from_queue_and_groups(ExportPreset::H264, &[], &[])
            .with_pending_imports(vec![card_file.clone(), gone]);
        let path = dir.path().join("last_session.json");
        snap.save_to(&path).unwrap();
        let loaded = LastSessionSnapshot::load_from(&path).unwrap();
        assert_eq!(loaded.existing_pending_imports(), vec![card_file]);

        // Snapshots saved before there were any have none.
        let old = r#"{"saved_at_utc": 1, "selected_preset": null, "items": []}"#;
        let old: LastSessionSnapshot = serde_json::from_str(old).unwrap();
        assert!(old.pending_imports.is_empty());
    }

    #[test]
    fn filters_statistics_by_period_prunes_retention_and_relinks_siblings() {
        let now = 1_770_000_000u64;
        let mut store = EncodeHistoryStore::default();
        store.record(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: now - 2 * 86_400,
            source_path: PathBuf::from("/media/recent.mov"),
            output_path: Some(PathBuf::from("/out/recent.mp4")),
            preset_name: "H.265".into(),
            outcome: EncodeOutcome::Succeeded,
            input_size_bytes: 1000,
            output_size_bytes: 400,
            media_duration_secs: Some(10.0),
            encode_duration_secs: 2.0,
            error_message: None,
            device_id: Some("d1".into()),
            machine_name: Some("Studio".into()),
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: Some(EncodeSourceFacts {
                container: Some("MOV".into()),
                video_codec: Some("PRORES".into()),
                audio_codec: Some("PCM".into()),
                width: Some(3840),
                height: Some(2160),
                fps: Some(25.0),
                audio_channels: Some(2),
            }),
            recipe: None,
            group_name: None,
        });
        store.record(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: now - 40 * 86_400,
            source_path: PathBuf::from("/media/old.mov"),
            output_path: None,
            preset_name: "H.264".into(),
            outcome: EncodeOutcome::Interrupted,
            input_size_bytes: 1000,
            output_size_bytes: 0,
            media_duration_secs: None,
            encode_duration_secs: 0.0,
            error_message: None,
            device_id: Some("d2".into()),
            machine_name: Some("Laptop".into()),
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        });

        let stats_7d = EncodeStatistics::from_entries_filtered(
            &store.entries,
            StatisticsPeriod::Days7,
            None,
            now,
        );
        assert_eq!(stats_7d.total_jobs, 1);
        assert_eq!(stats_7d.by_video_codec[0].label, "PRORES");
        assert_eq!(stats_7d.by_resolution[0].label, "4K UHD+");

        let stats_all = EncodeStatistics::from_entries_filtered(
            &store.entries,
            StatisticsPeriod::AllTime,
            None,
            now,
        );
        assert_eq!(stats_all.interrupted_jobs, 1);
        assert_eq!(stats_all.by_device.len(), 2);

        let removed = store.prune_by_retention_days(30, now);
        assert_eq!(removed, 1);
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.monthly_rollups.len(), 1);
        // Lifetime all-time stats retain pruned entry via monthly_rollups!
        let stats_with_rollup = store.statistics_filtered(StatisticsPeriod::AllTime, None);
        assert_eq!(stats_with_rollup.total_jobs, 2);
        assert_eq!(stats_with_rollup.interrupted_jobs, 1);

        // Crash recovery turns unfinished in_progress_entries into Interrupted & increments unexpected_exits
        let pending_id = store.begin_encode(EncodeHistoryEntry {
            id: Uuid::new_v4(),
            timestamp_utc: now,
            source_path: PathBuf::from("/media/crashed.mov"),
            output_path: None,
            preset_name: "H.265".into(),
            outcome: EncodeOutcome::Interrupted,
            input_size_bytes: 500,
            output_size_bytes: 0,
            media_duration_secs: None,
            encode_duration_secs: 0.0,
            error_message: None,
            device_id: None,
            machine_name: None,
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: None,
        });
        assert_eq!(store.in_progress_entries.len(), 1);
        assert_eq!(pending_id, store.in_progress_entries[0].id);
        let recovered = store.recover_interrupted_on_startup();
        assert_eq!(recovered, 1);
        assert_eq!(store.unexpected_exits, 1);
        assert!(store.in_progress_entries.is_empty());

        // Filtered CSV starts with UTF-8 BOM and respects period
        let csv_7d = store.export_summary_csv_filtered(StatisticsPeriod::Days7, None);
        assert!(csv_7d.starts_with('\u{FEFF}'));
        assert!(csv_7d.contains(StatisticsPeriod::Days7.label()));

        // Persisted relink updates source_path in entries
        let relinked_cnt = store.relink_source_path(
            Path::new("/media/crashed.mov"),
            Path::new("/moved/crashed.mov"),
        );
        assert_eq!(relinked_cnt, 1);

        // Sibling relinking
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.mov");
        let b = dir.path().join("b.mov");
        fs::write(&a, b"1").unwrap();
        fs::write(&b, b"2").unwrap();
        let missing = vec![PathBuf::from("/old/a.mov"), PathBuf::from("/old/b.mov")];
        let relinked = relink_sibling_paths(&missing, &a);
        assert_eq!(relinked.len(), 2);
        assert_eq!(relinked[1].1, b);
    }

    #[test]
    fn group_name_round_trips_and_survives_completion() {
        let entry = |id: Uuid, group_name: Option<&str>| EncodeHistoryEntry {
            id,
            timestamp_utc: 1_760_000_000,
            source_path: PathBuf::from("/media/clip.mov"),
            output_path: None,
            preset_name: "H.264".into(),
            outcome: EncodeOutcome::Succeeded,
            input_size_bytes: 1,
            output_size_bytes: 1,
            media_duration_secs: None,
            encode_duration_secs: 1.0,
            error_message: None,
            device_id: None,
            machine_name: None,
            source_paths: Vec::new(),
            is_merge: false,
            package_metadata: None,
            source_url: None,
            session_id: None,
            source_facts: None,
            recipe: None,
            group_name: group_name.map(str::to_string),
        };

        // Older history files have no group_name; new ones omit it when unset.
        let plain = serde_json::to_string(&entry(Uuid::new_v4(), None)).unwrap();
        assert!(!plain.contains("group_name"));
        let grouped = entry(Uuid::new_v4(), Some("Interviews"));
        let back: EncodeHistoryEntry =
            serde_json::from_str(&serde_json::to_string(&grouped).unwrap()).unwrap();
        assert_eq!(back.group_name.as_deref(), Some("Interviews"));

        // The item left its group mid-encode: the pending entry's group name is kept.
        let mut store = EncodeHistoryStore::default();
        let pending_id = store.begin_encode(entry(Uuid::new_v4(), Some("Interviews")));
        store.complete_encode(pending_id, entry(Uuid::new_v4(), None));
        assert_eq!(store.entries.first().unwrap().group_name.as_deref(), Some("Interviews"));

        // A group name on the final entry wins over the pending one.
        let pending_id = store.begin_encode(entry(Uuid::new_v4(), Some("Old")));
        store.complete_encode(pending_id, entry(Uuid::new_v4(), Some("New")));
        assert_eq!(store.entries.first().unwrap().group_name.as_deref(), Some("New"));
    }

    #[test]
    fn statistics_period_setting_defaults_to_thirty_days() {
        let fresh: crate::settings::AppSettings = toml::from_str("").expect("empty TOML parses");
        assert_eq!(fresh.statistics_period, StatisticsPeriod::Days30);
        assert_eq!(crate::settings::AppSettings::default().statistics_period, StatisticsPeriod::Days30);
        let saved = crate::settings::AppSettings {
            statistics_period: StatisticsPeriod::Year1,
            ..Default::default()
        };
        let back: crate::settings::AppSettings =
            toml::from_str(&toml::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.statistics_period, StatisticsPeriod::Year1);
    }
}
