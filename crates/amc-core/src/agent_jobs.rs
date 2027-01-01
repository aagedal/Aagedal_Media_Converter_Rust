//! Conversion jobs that agents start through the MCP server, shared with the app so they show
//! in the queue (Swift `ApplicationJobService` records). The MCP server writes every job to
//! `mcp_jobs.json` beside the settings file; the app reads it and asks for cancellation by
//! creating `mcp_job_cancels/<job id>`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// One job as the MCP server stores it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentJob {
    pub id: Uuid,
    #[serde(default)]
    pub owner_pid: Option<u32>,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub preset: String,
    /// `queued`, `running`, `cancelling`, `done`, `failed` or `cancelled`.
    pub state: String,
    pub progress: f64,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub created_at_utc: u64,
    pub finished_at_utc: Option<u64>,
}

impl AgentJob {
    pub fn is_active(&self) -> bool {
        matches!(self.state.as_str(), "queued" | "running" | "cancelling")
    }

    /// The queue status this job's row stands for, for the queue's status filter.
    pub fn queue_status(&self) -> crate::ConversionStatus {
        use crate::ConversionStatus;
        match self.state.as_str() {
            "queued" => ConversionStatus::Waiting,
            "running" | "cancelling" => ConversionStatus::Converting,
            "done" => ConversionStatus::Done,
            "cancelled" => ConversionStatus::Cancelled,
            _ => ConversionStatus::Failed,
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    crate::AppSettings::config_path().and_then(|p| p.parent().map(Path::to_path_buf))
}

pub fn agent_jobs_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("mcp_jobs.json"))
}

fn cancel_marker(jobs_file: &Path, id: Uuid) -> PathBuf {
    jobs_file
        .with_file_name("mcp_job_cancels")
        .join(id.to_string())
}

/// Every job in `jobs_file`; a missing or unreadable file has none.
pub fn load_agent_jobs(jobs_file: &Path) -> Vec<AgentJob> {
    std::fs::read_to_string(jobs_file)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Asks the MCP server running the job to cancel it.
pub fn request_agent_job_cancel(jobs_file: &Path, id: Uuid) -> std::io::Result<()> {
    let marker = cancel_marker(jobs_file, id);
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(marker, b"")
}

pub fn agent_job_cancel_requested(jobs_file: &Path, id: Uuid) -> bool {
    cancel_marker(jobs_file, id).exists()
}

pub fn clear_agent_job_cancel(jobs_file: &Path, id: Uuid) {
    let _ = std::fs::remove_file(cancel_marker(jobs_file, id));
}

/// The jobs the queue shows, oldest first: running ones, and ones that finished at or after
/// `since_utc` (Swift shows jobs updated since a minute before launch), minus dismissed ones.
pub fn visible_agent_jobs(
    jobs: Vec<AgentJob>,
    since_utc: u64,
    dismissed: &std::collections::HashSet<Uuid>,
) -> Vec<AgentJob> {
    let mut visible: Vec<AgentJob> = jobs
        .into_iter()
        .filter(|job| !dismissed.contains(&job.id))
        .filter(|job| job.is_active() || job.finished_at_utc.unwrap_or(0) >= since_utc)
        .collect();
    visible.sort_by_key(|job| (job.created_at_utc, job.id));
    visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn job(state: &str, created: u64, finished: Option<u64>) -> AgentJob {
        AgentJob {
            id: Uuid::new_v4(),
            owner_pid: Some(1),
            input_path: "/in.mov".into(),
            output_path: "/out.mp4".into(),
            preset: "H264".into(),
            state: state.into(),
            progress: 0.0,
            speed: None,
            eta: None,
            warnings: Vec::new(),
            error: None,
            created_at_utc: created,
            finished_at_utc: finished,
        }
    }

    #[test]
    fn shows_running_and_recently_finished_jobs() {
        let running = job("running", 50, None);
        let old = job("done", 10, Some(20));
        let recent = job("failed", 40, Some(120));
        let dismissed = job("done", 30, Some(130));
        let hidden = HashSet::from([dismissed.id]);
        let visible = visible_agent_jobs(
            vec![running.clone(), old, recent.clone(), dismissed],
            100,
            &hidden,
        );
        assert_eq!(visible, vec![recent, running]);
    }

    #[test]
    fn reads_jobs_and_cancel_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp_jobs.json");
        assert!(load_agent_jobs(&file).is_empty());
        let a = job("queued", 1, None);
        std::fs::write(&file, serde_json::to_string(&vec![a.clone()]).unwrap()).unwrap();
        assert_eq!(load_agent_jobs(&file), vec![a.clone()]);

        assert!(!agent_job_cancel_requested(&file, a.id));
        request_agent_job_cancel(&file, a.id).unwrap();
        assert!(agent_job_cancel_requested(&file, a.id));
        clear_agent_job_cancel(&file, a.id);
        assert!(!agent_job_cancel_requested(&file, a.id));
    }
}
