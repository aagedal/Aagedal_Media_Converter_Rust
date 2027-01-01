use amc_core::agent_jobs::AgentJob as PersistedMcpJob;
use amc_media::CancelFlag;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

pub(crate) const MAX_CONCURRENT_MCP_JOBS: usize = 4;
const MAX_RETAINED_MCP_JOBS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpJobState {
    Queued,
    Running,
    Cancelling,
    Done,
    Failed,
    Cancelled,
}

impl McpJobState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(crate) fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }

    pub(crate) fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct McpJobRecord {
    pub(crate) id: Uuid,
    pub(crate) owner_pid: u32,
    pub(crate) input_path: PathBuf,
    pub(crate) output_path: PathBuf,
    pub(crate) preset: String,
    pub(crate) state: McpJobState,
    pub(crate) progress: f64,
    pub(crate) speed: Option<String>,
    pub(crate) eta: Option<String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) error: Option<String>,
    pub(crate) created_at_utc: u64,
    pub(crate) finished_at_utc: Option<u64>,
    pub(crate) cancel_flag: CancelFlag,
    /// Started by `submit_conversion`, so it counts toward `MAX_CONCURRENT_MCP_JOBS`;
    /// `convert_media` jobs run inside their own request.
    pub(crate) background: bool,
}

impl McpJobRecord {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "job_id": self.id.to_string(),
            "input_path": self.input_path.display().to_string(),
            "output_path": self.output_path.display().to_string(),
            "preset": self.preset,
            "state": self.state.as_str(),
            "progress": self.progress,
            "speed": self.speed,
            "eta": self.eta,
            "warnings": self.warnings,
            "error": self.error,
            "created_at_utc": self.created_at_utc,
            "finished_at_utc": self.finished_at_utc,
        })
    }
}

static MCP_JOBS: OnceLock<Mutex<HashMap<Uuid, McpJobRecord>>> = OnceLock::new();
static SERVER_SHUTDOWN: OnceLock<CancelFlag> = OnceLock::new();

pub(crate) fn server_shutdown_flag() -> CancelFlag {
    SERVER_SHUTDOWN
        .get_or_init(|| Arc::new(AtomicBool::new(false)))
        .clone()
}

/// `mcp_jobs.json` beside the settings file, which the app reads to show agent jobs in its
/// queue. Unit tests use their own file so they never reach the app.
pub(crate) fn mcp_jobs_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/amc-mcp-test-jobs.json"))
    }
    #[cfg(not(test))]
    {
        amc_core::agent_jobs::agent_jobs_path()
    }
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let rc = unsafe { kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM means the process exists (owned by another user); ESRCH means it is gone.
        std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn lock_mcp_jobs_file(path: &Path) -> Option<std::fs::File> {
    let lock_path = path.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()
        .and_then(|f| f.lock().ok().map(|()| f))
}

fn load_persisted_mcp_jobs() -> HashMap<Uuid, McpJobRecord> {
    let Some(path) = mcp_jobs_path() else {
        return HashMap::new();
    };
    let _lock = lock_mcp_jobs_file(&path);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<PersistedMcpJob>>(&raw) else {
        return HashMap::new();
    };
    let mut map = HashMap::with_capacity(items.len());
    for item in items {
        let owner_alive = item.owner_pid.is_some_and(is_pid_alive);
        let (state, error) = match item.state.as_str() {
            "done" => (McpJobState::Done, item.error),
            "cancelled" => (McpJobState::Cancelled, item.error),
            "failed" => (McpJobState::Failed, item.error),
            "queued" if owner_alive => (McpJobState::Queued, item.error),
            "running" if owner_alive => (McpJobState::Running, item.error),
            "cancelling" if owner_alive => (McpJobState::Cancelling, item.error),
            _ => (
                McpJobState::Failed,
                item.error
                    .or_else(|| Some("Interrupted by MCP server restart".to_string())),
            ),
        };
        map.insert(
            item.id,
            McpJobRecord {
                id: item.id,
                owner_pid: item.owner_pid.unwrap_or(0),
                input_path: item.input_path,
                output_path: item.output_path,
                preset: item.preset,
                state,
                progress: item.progress,
                speed: item.speed,
                eta: item.eta,
                warnings: item.warnings,
                error,
                created_at_utc: item.created_at_utc,
                finished_at_utc: item.finished_at_utc,
                cancel_flag: Arc::new(AtomicBool::new(false)),
                background: true,
            },
        );
    }
    map
}

pub(crate) fn save_persisted_mcp_jobs(jobs: &HashMap<Uuid, McpJobRecord>) {
    let Some(path) = mcp_jobs_path() else {
        return;
    };
    let _lock = lock_mcp_jobs_file(&path);
    let my_pid = std::process::id();
    // Read-merge-write under lock so concurrent MCP server processes never clobber each other's
    // live jobs on disk.
    let mut merged: HashMap<Uuid, PersistedMcpJob> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<PersistedMcpJob>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.owner_pid != Some(my_pid))
        .map(|item| (item.id, item))
        .collect();
    for r in jobs.values() {
        // Only write records owned by this process; foreign-PID records loaded at startup must
        // never clobber fresher state (e.g. `Done`) written on disk by their owning process.
        if r.owner_pid != my_pid {
            continue;
        }
        merged.insert(
            r.id,
            PersistedMcpJob {
                id: r.id,
                owner_pid: Some(r.owner_pid),
                input_path: r.input_path.clone(),
                output_path: r.output_path.clone(),
                preset: r.preset.clone(),
                state: r.state.as_str().to_string(),
                progress: r.progress,
                speed: r.speed.clone(),
                eta: r.eta.clone(),
                warnings: r.warnings.clone(),
                error: r.error.clone(),
                created_at_utc: r.created_at_utc,
                finished_at_utc: r.finished_at_utc,
            },
        );
    }
    let list: Vec<PersistedMcpJob> = merged.into_values().collect();
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = amc_core::atomic_write_string(&path, &json);
    }
}

pub(crate) fn mcp_jobs() -> &'static Mutex<HashMap<Uuid, McpJobRecord>> {
    MCP_JOBS.get_or_init(|| Mutex::new(load_persisted_mcp_jobs()))
}

pub(crate) fn prune_finished_mcp_jobs(jobs: &mut HashMap<Uuid, McpJobRecord>) {
    if jobs.len() <= MAX_RETAINED_MCP_JOBS {
        return;
    }
    let mut finished: Vec<(Uuid, u64)> = jobs
        .iter()
        .filter(|(_, r)| r.state.is_terminal())
        .map(|(id, r)| (*id, r.finished_at_utc.unwrap_or(r.created_at_utc)))
        .collect();
    finished.sort_by_key(|(_, ts)| *ts);
    let excess = jobs.len().saturating_sub(MAX_RETAINED_MCP_JOBS);
    for (id, _) in finished.into_iter().take(excess) {
        jobs.remove(&id);
    }
}

/// Cancels all active jobs owned by the current process and returns `true` if any were active.
pub(crate) fn cancel_owned_active_jobs() -> bool {
    let mut had_active = false;
    if let Ok(mut guard) = mcp_jobs().lock() {
        let my_pid = std::process::id();
        for rec in guard.values_mut() {
            if rec.owner_pid == my_pid && rec.state.is_active() {
                rec.cancel_flag.store(true, Ordering::Release);
                rec.state = McpJobState::Cancelling;
                had_active = true;
            }
        }
    }
    had_active
}

/// Polls briefly until owned active jobs finish shutting down, up to `timeout`.
pub(crate) fn wait_for_owned_jobs_shutdown(timeout: std::time::Duration) {
    let my_pid = std::process::id();
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        let still_active = mcp_jobs()
            .lock()
            .map(|g| {
                g.values()
                    .any(|r| r.owner_pid == my_pid && r.state.is_active())
            })
            .unwrap_or(false);
        if !still_active {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

pub(crate) fn handle_get_job(args: &Value) -> Result<Value, String> {
    let raw_id = args
        .get("job_id")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `job_id`")?;
    let id = Uuid::parse_str(raw_id).map_err(|_| format!("Invalid job_id `{raw_id}`"))?;
    let guard = mcp_jobs()
        .lock()
        .map_err(|_| "Job registry lock poisoned".to_string())?;
    let rec = guard
        .get(&id)
        .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
    Ok(rec.to_json())
}

pub(crate) fn handle_list_jobs() -> Result<Value, String> {
    let guard = mcp_jobs()
        .lock()
        .map_err(|_| "Job registry lock poisoned".to_string())?;
    let mut records: Vec<&McpJobRecord> = guard.values().collect();
    records.sort_by_key(|a| std::cmp::Reverse(a.created_at_utc));
    let jobs: Vec<Value> = records.into_iter().map(McpJobRecord::to_json).collect();
    Ok(json!({ "count": jobs.len(), "jobs": jobs }))
}

pub(crate) fn handle_cancel_job(args: &Value) -> Result<Value, String> {
    let raw_id = args
        .get("job_id")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `job_id`")?;
    let id = Uuid::parse_str(raw_id).map_err(|_| format!("Invalid job_id `{raw_id}`"))?;
    let mut guard = mcp_jobs()
        .lock()
        .map_err(|_| "Job registry lock poisoned".to_string())?;
    let rec = guard
        .get_mut(&id)
        .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
    if rec.owner_pid != std::process::id() {
        return Err(format!(
            "Cannot cancel job `{raw_id}` owned by another MCP server process (pid {})",
            rec.owner_pid
        ));
    }
    let transitioned = if matches!(rec.state, McpJobState::Queued | McpJobState::Running) {
        rec.cancel_flag.store(true, Ordering::Release);
        rec.state = McpJobState::Cancelling;
        true
    } else {
        false
    };
    let out = rec.to_json();
    if transitioned {
        save_persisted_mcp_jobs(&guard);
    }
    Ok(out)
}

pub(crate) fn handle_wait_for_job(args: &Value, cancel: CancelFlag) -> Result<Value, String> {
    let raw_id = args
        .get("job_id")
        .and_then(Value::as_str)
        .ok_or("Missing required argument `job_id`")?;
    let id = Uuid::parse_str(raw_id)
        .map_err(|e| format!("Invalid job_id UUID `{raw_id}`: {e}"))?;
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_f64)
        .unwrap_or(30.0)
        .clamp(0.1, 300.0);
    let known_state = args
        .get("known_state")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs_f64(timeout_secs);
    loop {
        let snapshot = {
            let guard = mcp_jobs()
                .lock()
                .map_err(|_| "Job registry poisoned".to_string())?;
            let rec = guard
                .get(&id)
                .ok_or_else(|| format!("Unknown job_id `{raw_id}`"))?;
            (rec.state, rec.to_json())
        };
        let is_terminal = snapshot.0.is_terminal();
        let state_changed = known_state.as_deref().is_some_and(|ks| {
            let cur = snapshot
                .1
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            !cur.is_empty() && cur != ks
        });
        if is_terminal
            || state_changed
            || cancel.load(Ordering::Acquire)
            || std::time::Instant::now() >= deadline
        {
            let mut payload = snapshot.1;
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("timed_out".into(), json!(!is_terminal && !state_changed));
            }
            return Ok(payload);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
