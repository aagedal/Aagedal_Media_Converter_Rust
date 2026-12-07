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
}

impl EncodeOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Succeeded => "Done",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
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

/// Aggregate statistics derived from encode history (ported from Swift `EncodeStatistics.swift`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EncodeStatistics {
    pub total_jobs: usize,
    pub succeeded_jobs: usize,
    pub failed_jobs: usize,
    pub cancelled_jobs: usize,
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub total_media_duration_secs: f64,
    pub total_encode_duration_secs: f64,
    pub by_preset: Vec<PresetStatsRow>,
}

impl EncodeStatistics {
    pub fn from_entries(entries: &[EncodeHistoryEntry]) -> Self {
        let mut stats = Self {
            total_jobs: entries.len(),
            ..Default::default()
        };
        let mut preset_map: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new();

        for entry in entries {
            match entry.outcome {
                EncodeOutcome::Succeeded => {
                    stats.succeeded_jobs += 1;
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
                }
                EncodeOutcome::Failed => stats.failed_jobs += 1,
                EncodeOutcome::Cancelled => stats.cancelled_jobs += 1,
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
    }

    pub fn statistics(&self) -> EncodeStatistics {
        EncodeStatistics::from_entries(&self.entries)
    }

    pub fn export_json(&self) -> String {
        let payload = serde_json::json!({
            "statistics": self.statistics(),
            "entries": self.entries,
        });
        serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn export_csv(&self) -> String {
        let mut out = String::from(
            "timestamp_utc,outcome,preset,source_path,output_path,input_bytes,output_bytes,media_duration_s,encode_duration_s,speed_x,error\n",
        );
        for e in &self.entries {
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
        let stats = self.statistics();
        let mut md = String::from("# Aagedal Media Converter — Encode Statistics Report\n\n");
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
        let stats = self.statistics();
        let mut out = String::from("section,key,value,completed,failed,other\r\n");
        let mut add = |section: &str, key: &str, val: &str| {
            out.push_str(&format!(
                "{},{},{},,,\r\n",
                csv_escape(section),
                csv_escape(key),
                csv_escape(val)
            ));
        };
        add("report", "generated_at", &format_utc_timestamp(now_utc_secs()));
        add("overview", "encodes", &stats.total_jobs.to_string());
        add("overview", "succeeded", &stats.succeeded_jobs.to_string());
        add("overview", "failed", &stats.failed_jobs.to_string());
        add("overview", "cancelled", &stats.cancelled_jobs.to_string());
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
        out
    }

    /// Generates a self-contained printable HTML/SVG encode statistics report (printable directly
    /// to PDF from any browser on Linux/macOS, porting Swift `EncodeStatisticsPDF.swift`).
    pub fn export_report_html(&self) -> String {
        let stats = self.statistics();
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
                "<text x=\"8\" y=\"{}\" fill=\"#cbd5e1\" font-size=\"12\">{name}</text>\
                 <rect x=\"180\" y=\"{}\" width=\"{bar_w:.1}\" height=\"18\" rx=\"4\" fill=\"#38bdf8\"/>\
                 <text x=\"{}\" y=\"{}\" fill=\"#f8fafc\" font-size=\"12\">{} ({})</text>",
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

        format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <title>Aagedal Media Converter — Encode Statistics</title>\
             <style>\
             body{{font-family:system-ui,-apple-system,sans-serif;background:#0f172a;color:#e2e8f0;margin:24px;}}\
             @media print{{body{{background:#fff;color:#0f172a;}}.card{{border:1px solid #cbd5e1;background:#f8fafc;}}}}\
             .grid{{display:grid;grid-template-columns:repeat(4,minmax(140px,1fr));gap:12px;margin:16px 0;}}\
             .card{{background:#1e293b;border-radius:8px;padding:12px 14px;}}\
             .k{{font-size:12px;color:#94a3b8;}}.v{{font-size:20px;font-weight:700;margin-top:4px;}}\
             table{{width:100%;border-collapse:collapse;margin-top:16px;}}\
             th,td{{padding:8px 10px;border-bottom:1px solid #334155;text-align:left;}}\
             .num{{text-align:right;font-variant-numeric:tabular-nums;}}\
             </style></head><body>\
             <h1>Aagedal Media Converter — Encode Statistics</h1>\
             <p class=\"k\">Generated {generated} UTC</p>\
             <div class=\"grid\">\
               <div class=\"card\"><div class=\"k\">Total Encodes</div><div class=\"v\">{} ({} ok / {} fail)</div></div>\
               <div class=\"card\"><div class=\"k\">Space Saved</div><div class=\"v\">{saved_str}</div></div>\
               <div class=\"card\"><div class=\"k\">Media Encoded</div><div class=\"v\">{}</div></div>\
               <div class=\"card\"><div class=\"k\">Avg Speed</div><div class=\"v\">{speed_str}</div></div>\
             </div>\
             <h2>Presets</h2>\
             <svg width=\"100%\" viewBox=\"0 0 680 {chart_h}\" xmlns=\"http://www.w3.org/2000/svg\">{svg_bars}</svg>\
             <table><thead><tr><th>Preset</th><th class=\"num\">Files</th><th class=\"num\">Input</th><th class=\"num\">Output</th></tr></thead>\
             <tbody>{table_rows}</tbody></table>\
             </body></html>",
            stats.total_jobs,
            stats.succeeded_jobs,
            stats.failed_jobs,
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
        }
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
            items: group.items.iter().map(SavedQueueItem::from_queue_item).collect(),
        }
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
        }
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
            .filter_map(|g| {
                let items: Vec<SavedQueueItem> = g
                    .items
                    .iter()
                    .filter(|item| item.source_path.exists())
                    .cloned()
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some(SavedEncodingGroup {
                        items,
                        ..g.clone()
                    })
                }
            })
            .collect()
    }

    pub fn clear_saved() {
        if let Some(path) = Self::default_path() {
            let _ = fs::remove_file(path);
        }
    }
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
    }
}
