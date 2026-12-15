//! Cross-platform tool binary & local ML model diagnostics (ported from Swift
//! `ToolDiagnostics.swift` and `ModelDiagnostics.swift`).
//!
//! Inspects ELF (Linux), thin/fat Mach-O (macOS), and `#!` script headers safely without executing
//! helpers that lack a read-only version flag (`avmenc`, `avmdec`), and verifies local model files
//! (Silero VAD, Whisper GGML, HuggingFace wav2vec2) without loading weights.

use crate::binaries::{MediaBinaries, probe_tool_version};
use crate::transcription::find_local_whisper_model;
use crate::wav2vec2::{find_local_wav2vec2_model, is_valid_wav2vec2_model_dir};
use amc_core::AppSettings;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDiagnostic {
    pub id: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub architecture: String,
    pub executable: bool,
    pub compatible: bool,
    pub version: Option<String>,
    pub failure: Option<String>,
    pub note: Option<String>,
}

impl ToolDiagnostic {
    pub fn is_healthy(&self) -> bool {
        self.executable && self.compatible && self.failure.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDiagnostic {
    pub id: String,
    pub name: String,
    pub path: Option<PathBuf>,
    pub available: bool,
    pub size_bytes: Option<u64>,
    pub message: String,
}

/// Inspects a binary file's leading header bytes (ELF, Mach-O thin/fat, or `#!` script)
/// and returns `(architecture_label, is_compatible_with_host)`.
pub fn inspect_binary_architecture(header: &[u8]) -> (String, bool) {
    inspect_binary_architecture_for_host(header, std::env::consts::ARCH)
}

pub fn inspect_binary_architecture_for_host(header: &[u8], host_arch: &str) -> (String, bool) {
    inspect_binary_architecture_for_target(header, std::env::consts::OS, host_arch)
}

pub fn inspect_binary_architecture_for_target(
    header: &[u8],
    host_os: &str,
    host_arch: &str,
) -> (String, bool) {
    if header.starts_with(b"#!") {
        return ("Script (interpreter-dependent)".to_string(), true);
    }

    // Linux / BSD ELF binary
    if header.len() >= 20 && &header[0..4] == b"\x7fELF" {
        let is_le = header[5] != 2;
        let machine = if is_le {
            u16::from_le_bytes([header[18], header[19]])
        } else {
            u16::from_be_bytes([header[18], header[19]])
        };
        let arch = match machine {
            0x3E => "x86_64",
            0xB7 => "aarch64",
            0x03 => "i386",
            0x28 => "arm",
            0xF3 => "riscv64",
            _ => "ELF (unknown)",
        };
        let os_ok = matches!(host_os, "linux" | "freebsd" | "openbsd" | "netbsd");
        let arch_ok = matches!(
            (host_arch, arch),
            ("x86_64", "x86_64" | "i386")
                | ("aarch64", "aarch64" | "arm")
                | ("riscv64", "riscv64")
                | (_, "ELF (unknown)")
        );
        return (arch.to_string(), os_ok && arch_ok);
    }

    // macOS thin or fat Mach-O binary
    if let Some(cpus) = parse_macho_cpus(header) {
        let labels: Vec<&'static str> = cpus
            .iter()
            .map(|&cpu| match cpu {
                0x0100_000C => "arm64",
                0x0100_0007 => "x86_64",
                12 => "arm",
                7 => "i386",
                _ => "unknown",
            })
            .collect();
        let all_known = cpus
            .iter()
            .all(|&c| matches!(c, 0x0100_000C | 0x0100_0007 | 12 | 7));
        let os_ok = host_os == "macos";
        let arch_ok = if !all_known {
            true
        } else {
            match host_arch {
                // Apple Silicon runs arm64 natively and x86_64 via Rosetta
                "aarch64" => cpus.contains(&0x0100_000C) || cpus.contains(&0x0100_0007),
                "x86_64" => cpus.contains(&0x0100_0007),
                _ => false,
            }
        };
        return (labels.join(", "), os_ok && arch_ok);
    }

    ("Unknown".to_string(), false)
}

fn parse_macho_cpus(header: &[u8]) -> Option<Vec<u32>> {
    if header.len() < 8 {
        return None;
    }
    let word = |off: usize, le: bool| -> u32 {
        let b = [header[off], header[off + 1], header[off + 2], header[off + 3]];
        if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let magic = word(0, false);
    match magic {
        0xCEFA_EDFE | 0xCFFA_EDFE => Some(vec![word(4, true)]),
        0xFEED_FACE | 0xFEED_FACF => Some(vec![word(4, false)]),
        0xCAFE_BABE | 0xCAFE_BABF | 0xBEBA_FECA | 0xBFBA_FECA => {
            let le = matches!(magic, 0xBEBA_FECA | 0xBFBA_FECA);
            let count = word(4, le) as usize;
            let stride = if matches!(magic, 0xCAFE_BABF | 0xBFBA_FECA) {
                32
            } else {
                20
            };
            if count == 0 || count > (header.len() - 8) / stride {
                return None;
            }
            Some((0..count).map(|i| word(8 + i * stride, le)).collect())
        }
        _ => None,
    }
}

fn read_binary_header(path: &Path) -> Option<Vec<u8>> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut f = File::open(&resolved).ok()?;
    let mut buf = vec![0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn is_executable_regular_file(path: &Path) -> bool {
    let Ok(resolved) = fs::canonicalize(path) else {
        return false;
    };
    let Ok(meta) = fs::metadata(&resolved) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Checks a single external tool binary safely (never launching `avmenc`/`avmdec` without a flag).
pub fn diagnose_tool(
    id: &str,
    name: &str,
    path: Option<&Path>,
    version_flag: Option<&str>,
) -> ToolDiagnostic {
    let Some(path) = path else {
        return ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: None,
            architecture: "—".to_string(),
            executable: false,
            compatible: false,
            version: None,
            failure: Some("Binary not found in overrides, bundle, or PATH.".to_string()),
            note: None,
        };
    };

    let executable = is_executable_regular_file(path);
    let header = read_binary_header(path).unwrap_or_default();
    let (architecture, compatible) = inspect_binary_architecture(&header);

    if !executable {
        return ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: Some(path.to_path_buf()),
            architecture,
            executable: false,
            compatible,
            version: None,
            failure: Some("File is missing or does not have executable permissions.".to_string()),
            note: None,
        };
    }

    if !compatible {
        return ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: Some(path.to_path_buf()),
            architecture,
            executable: true,
            compatible: false,
            version: None,
            failure: Some(format!(
                "Binary architecture is incompatible with host ({}).",
                std::env::consts::ARCH
            )),
            note: None,
        };
    }

    let Some(flag) = version_flag else {
        return ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: Some(path.to_path_buf()),
            architecture,
            executable: true,
            compatible: true,
            version: None,
            failure: None,
            note: Some(
                "Availability and architecture verified (read-only version flag not invoked)."
                    .to_string(),
            ),
        };
    };

    match probe_tool_version(path, flag) {
        Some(ver) => ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: Some(path.to_path_buf()),
            architecture,
            executable: true,
            compatible: true,
            version: Some(ver.chars().take(240).collect()),
            failure: None,
            note: None,
        },
        None => ToolDiagnostic {
            id: id.to_string(),
            name: name.to_string(),
            path: Some(path.to_path_buf()),
            architecture,
            executable: true,
            compatible: true,
            version: None,
            failure: Some(format!("Failed to read version output using `{flag}`.")),
            note: None,
        },
    }
}

/// Runs read-only diagnostics across all configured external media & helper tools.
pub fn run_tool_diagnostics(binaries: &MediaBinaries) -> Vec<ToolDiagnostic> {
    let checks: &[(&str, &str, Option<&Path>, Option<&str>)] = &[
        ("ffmpeg", "FFmpeg", binaries.ffmpeg.as_deref(), Some("-version")),
        ("ffprobe", "FFprobe", binaries.ffprobe.as_deref(), Some("-version")),
        ("bmxtranswrap", "BMX transwrap", binaries.bmxtranswrap.as_deref(), Some("--version")),
        ("mxf2raw", "BMX mxf2raw", binaries.mxf2raw.as_deref(), Some("--version")),
        ("raw2bmx", "BMX raw2bmx", binaries.raw2bmx.as_deref(), Some("--version")),
        ("yt-dlp", "yt-dlp", binaries.yt_dlp.as_deref(), Some("--version")),
        ("yt-dlp-rs", "yt-dlp-rs", binaries.yt_dlp_rs.as_deref(), Some("--version")),
        ("deno", "Deno JS Runtime", binaries.deno.as_deref(), Some("--version")),
        ("whisper", "Whisper CLI", binaries.whisper.as_deref(), Some("--help")),
        ("rclone", "rclone", binaries.rclone.as_deref(), Some("--version")),
        ("tesseract", "Tesseract OCR", binaries.tesseract.as_deref(), Some("--version")),
        ("mkvextract", "mkvextract (VOBSUB)", binaries.mkvextract.as_deref(), Some("--version")),
        // AVM helpers do not have a verified read-only version flag; inspect header only.
        ("avmenc", "AV2 encoder (avmenc)", binaries.avmenc.as_deref(), None),
        ("avmdec", "AV2 decoder (avmdec)", binaries.avmdec.as_deref(), None),
        ("ssimulacra2", "SSIMULACRA2", binaries.ssimulacra2.as_deref(), Some("--version")),
        ("amc-mcp", "MCP Agent Server", binaries.mcp_server.as_deref(), None),
    ];

    let mut out: Vec<ToolDiagnostic> = Vec::with_capacity(checks.len() + 1);
    out.push(diagnose_libmpv());
    out.extend(
        checks
            .iter()
            .map(|&(id, name, path, flag)| diagnose_tool(id, name, path, flag)),
    );
    out
}

/// Checks whether the runtime `libmpv` shared library used for embedded preview can be loaded.
pub fn diagnose_libmpv() -> ToolDiagnostic {
    match crate::mpv::probe_libmpv_library_path() {
        Ok(lib_path) => {
            let p = PathBuf::from(&lib_path);
            let arch = if p.is_file() {
                read_binary_header(&p)
                    .map(|h| inspect_binary_architecture(&h).0)
                    .unwrap_or_else(|| std::env::consts::ARCH.to_string())
            } else {
                std::env::consts::ARCH.to_string()
            };
            ToolDiagnostic {
                id: "libmpv".to_string(),
                name: "libmpv (Preview)".to_string(),
                path: Some(p),
                architecture: arch,
                executable: true,
                compatible: true,
                version: Some("Loaded via runtime FFI".to_string()),
                failure: None,
                note: None,
            }
        }
        Err(err) => ToolDiagnostic {
            id: "libmpv".to_string(),
            name: "libmpv (Preview)".to_string(),
            path: None,
            architecture: "—".to_string(),
            executable: false,
            compatible: false,
            version: None,
            failure: Some(err),
            note: None,
        },
    }
}

/// Checks whether a local model file is a non-empty readable regular file (without loading weights).
pub fn model_file_is_available(path: &Path) -> Option<u64> {
    let resolved = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    File::open(&resolved).ok()?;
    Some(meta.len())
}

/// Runs read-only diagnostics across local AI/speech models (Silero VAD, Whisper GGML, wav2vec2).
pub fn run_model_diagnostics(settings: &AppSettings, binaries: &MediaBinaries) -> Vec<ModelDiagnostic> {
    let mut out = Vec::new();

    // 1. Silero VAD GGML model
    let silero_path = binaries.silero_vad.clone();
    let silero_size = silero_path.as_deref().and_then(model_file_is_available);
    out.push(ModelDiagnostic {
        id: "silero-vad".to_string(),
        name: "Silero VAD Model".to_string(),
        path: silero_path,
        available: silero_size.is_some(),
        size_bytes: silero_size,
        message: if silero_size.is_some() {
            "Local Silero VAD model file is readable.".to_string()
        } else {
            "Silero VAD model missing or unreadable. Configure path in Settings → Transcription."
                .to_string()
        },
    });

    // 2. Whisper GGML model
    let whisper_cfg = amc_core::WhisperConfig {
        model: settings.whisper_model,
        model_path: settings.whisper_model_path.clone(),
        ..Default::default()
    };
    let whisper_path = find_local_whisper_model(&whisper_cfg);
    let whisper_size = whisper_path.as_deref().and_then(model_file_is_available);
    out.push(ModelDiagnostic {
        id: "whisper-model".to_string(),
        name: format!("Whisper Model ({})", settings.whisper_model.label()),
        path: whisper_path,
        available: whisper_size.is_some(),
        size_bytes: whisper_size,
        message: if whisper_size.is_some() {
            "Local Whisper GGML weights file is readable.".to_string()
        } else {
            "Whisper GGML model missing. Download or select it in Settings → Transcription."
                .to_string()
        },
    });

    // 3. Wav2Vec2 forced alignment model directory
    let w2v_dir = find_local_wav2vec2_model(settings.wav2vec2_model_dir.as_deref());
    let w2v_ok = w2v_dir
        .as_deref()
        .is_some_and(is_valid_wav2vec2_model_dir);
    let w2v_size = w2v_dir.as_deref().filter(|_| w2v_ok).and_then(|d| {
        if let Ok(meta) = fs::metadata(d.join("model.safetensors")) {
            return Some(meta.len());
        }
        // Support sharded safetensors weights (e.g. model-00001-of-00002.safetensors)
        let sum: u64 = fs::read_dir(d)
            .ok()?
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".safetensors"))
            })
            .filter_map(|e| e.metadata().ok().map(|m| m.len()))
            .sum();
        (sum > 0).then_some(sum)
    });
    out.push(ModelDiagnostic {
        id: "wav2vec2-model".to_string(),
        name: "Wav2Vec2 Alignment Model".to_string(),
        path: w2v_dir,
        available: w2v_ok,
        size_bytes: w2v_size,
        message: if w2v_ok {
            "Local wav2vec2 config.json, vocab.json, and model.safetensors are readable."
                .to_string()
        } else {
            "Optional wav2vec2 alignment model not installed (required only for CTC word alignment)."
                .to_string()
        },
    });

    out
}

/// Formats a copyable plain-text diagnostics report for bug reports and troubleshooting.
pub fn format_diagnostics_report(tools: &[ToolDiagnostic], models: &[ModelDiagnostic]) -> String {
    let mut out = format!(
        "Aagedal Media Converter Diagnostics ({} / {})\n\n[Tools]\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for t in tools {
        let status = if t.is_healthy() { "OK" } else { "MISSING/ERR" };
        let path = t
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "—".to_string());
        let detail = t
            .version
            .as_deref()
            .or(t.note.as_deref())
            .or(t.failure.as_deref())
            .unwrap_or("");
        out.push_str(&format!(
            "- {:<22} [{status}] arch={} path={path} {}\n",
            t.name, t.architecture, detail
        ));
    }
    out.push_str("\n[Models]\n");
    for m in models {
        let status = if m.available { "OK" } else { "MISSING" };
        let path = m
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "—".to_string());
        let size = m
            .size_bytes
            .map(amc_core::format_bytes)
            .unwrap_or_else(|| "—".to_string());
        out.push_str(&format!(
            "- {:<24} [{status}] size={size} path={path} ({})\n",
            m.name, m.message
        ));
    }
    out
}

/// Result of a live JSON-RPC handshake test against `aagedal-media-converter-mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSelfTestReport {
    pub ok: bool,
    pub binary_path: PathBuf,
    pub protocol_version: Option<String>,
    pub server_version: Option<String>,
    pub tool_count: usize,
    pub latency_ms: u64,
    pub message: String,
}

/// Spawns `mcp_binary`, executes JSON-RPC `initialize` + `notifications/initialized` + `tools/list`,
/// and verifies the server responds cleanly (Swift 4.8 `AgentAccessSettingsView` self-test).
pub fn probe_mcp_server(mcp_binary: &Path) -> McpSelfTestReport {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let started = Instant::now();
    let fail = |msg: String| McpSelfTestReport {
        ok: false,
        binary_path: mcp_binary.to_path_buf(),
        protocol_version: None,
        server_version: None,
        tool_count: 0,
        latency_ms: started.elapsed().as_millis() as u64,
        message: msg,
    };

    if !is_executable_regular_file(mcp_binary) {
        return fail("MCP binary is missing or not executable.".into());
    }

    let mut child = match Command::new(mcp_binary)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => return fail(format!("Failed to launch MCP server: {err}")),
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return fail("Failed to open MCP stdin pipe.".into());
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return fail("Failed to open MCP stdout pipe.".into());
    };

    let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"amc-diagnostics","version":"5.0"}}}"#;
    let init_notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;

    if writeln!(stdin, "{init_req}\n{init_notif}\n{list_req}").is_err() || stdin.flush().is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return fail("Failed to send JSON-RPC handshake to MCP server.".into());
    }
    drop(stdin);

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        for _ in 0..8 {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut protocol_version = None;
    let mut server_version = None;
    let mut tool_count = 0usize;
    let mut saw_init = false;
    let mut saw_tools = false;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !(saw_init && saw_tools) {
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            let _ = child.kill();
            let _ = child.wait();
            return fail("MCP server self-test timed out after 5 seconds.".into());
        };
        let line = match rx.recv_timeout(remaining) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                return fail("MCP server self-test timed out after 5 seconds.".into());
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let id = val.get("id").and_then(|v| v.as_i64());
            if id == Some(1)
                && let Some(res) = val.get("result")
            {
                saw_init = true;
                protocol_version = res
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                server_version = res
                    .get("serverInfo")
                    .and_then(|s| s.get("version"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
            } else if id == Some(2)
                && let Some(tools) = val
                    .get("result")
                    .and_then(|r| r.get("tools"))
                    .and_then(|t| t.as_array())
            {
                saw_tools = true;
                tool_count = tools.len();
            }
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    let latency_ms = started.elapsed().as_millis() as u64;

    if saw_init && saw_tools {
        let message = format!(
            "Connected (protocol {}, {tool_count} tools, {latency_ms} ms)",
            protocol_version.as_deref().unwrap_or("unknown")
        );
        McpSelfTestReport {
            ok: true,
            binary_path: mcp_binary.to_path_buf(),
            protocol_version,
            server_version,
            tool_count,
            latency_ms,
            message,
        }
    } else {
        fail("MCP server did not complete initialize + tools/list handshake.".into())
    }
}

/// Result of checking GitHub Releases for a newer application version (Swift `UpdateChecker.swift`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseUpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: Option<String>,
}

/// Compares two semantic version strings (ignoring leading `v` and optional pre-release suffixes).
pub fn is_newer_release_version(current: &str, latest: &str) -> bool {
    let parse_tuple = |raw: &str| -> (u64, u64, u64, bool) {
        let clean = raw.trim().trim_start_matches(['v', 'V']);
        let (core, is_pre) = match clean.split_once('-') {
            Some((c, _)) => (c, true),
            None => (clean, false),
        };
        let mut parts = core.split('.').map(|s| s.parse::<u64>().unwrap_or(0));
        let maj = parts.next().unwrap_or(0);
        let min = parts.next().unwrap_or(0);
        let pat = parts.next().unwrap_or(0);
        (maj, min, pat, is_pre)
    };
    let (cmaj, cmin, cpat, cpre) = parse_tuple(current);
    let (lmaj, lmin, lpat, lpre) = parse_tuple(latest);
    match (lmaj, lmin, lpat).cmp(&(cmaj, cmin, cpat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        // Final release (5.0.0) is newer than pre-release (5.0.0-alpha.1)
        std::cmp::Ordering::Equal => cpre && !lpre,
    }
}

/// Queries GitHub Releases API via `curl` for the latest release of `aagedal-media-converter-rs`.
pub fn check_latest_github_release(current_version: &str) -> Result<ReleaseUpdateCheck, String> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            "10",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: Aagedal-Media-Converter-RS",
            "https://api.github.com/repos/aagedal/aagedal-media-converter-rs/releases/latest",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "No published GitHub release found yet (or offline).".to_string()
        } else {
            stderr
        });
    }

    let val: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        return Err("GitHub release response did not include tag_name.".to_string());
    }
    let default_releases = "https://github.com/aagedal/aagedal-media-converter-rs/releases";
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|u| u.starts_with("https://"))
        .unwrap_or(default_releases)
        .to_string();
    let release_notes = val
        .get("body")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let latest_clean = tag.trim_start_matches(['v', 'V']).to_string();
    let update_available = is_newer_release_version(current_version, &latest_clean);
    Ok(ReleaseUpdateCheck {
        current_version: current_version.to_string(),
        latest_version: latest_clean,
        update_available,
        release_url,
        release_notes,
    })
}

/// Returns available free disk space in bytes on the volume containing `path` (e.g. `std::env::temp_dir()`).
pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let out = Command::new("df")
            .args(["-Pk"])
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let data_line = text.lines().nth(1)?;
        // POSIX `df -Pk`: Filesystem 1024-blocks Used Available Capacity Mounted-on.
        // Locate the `%` capacity column so filesystem names with spaces don't shift indices.
        let tokens: Vec<&str> = data_line.split_whitespace().collect();
        let cap_idx = tokens.iter().position(|t| t.ends_with('%'))?;
        let avail_kb = tokens.get(cap_idx.checked_sub(1)?)?.parse::<u64>().ok()?;
        Some(avail_kb.saturating_mul(1024))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_release_tags_correctly() {
        assert!(is_newer_release_version("5.0.0-alpha.1", "5.0.0"));
        assert!(is_newer_release_version("5.0.0", "5.0.1"));
        assert!(is_newer_release_version("5.0.0", "v5.1.0"));
        assert!(!is_newer_release_version("5.0.0", "5.0.0"));
        assert!(!is_newer_release_version("5.1.0", "5.0.9"));
        assert!(!is_newer_release_version("5.0.0", "5.0.0-alpha.2"));
    }

    #[test]
    fn measures_temp_dir_free_space() {
        #[cfg(unix)]
        {
            let free = available_disk_bytes(&std::env::temp_dir());
            assert!(free.is_some_and(|b| b > 0));
        }
    }

    #[test]
    fn detects_elf_macho_and_script_architectures() {
        assert_eq!(
            inspect_binary_architecture_for_host(b"#!/usr/bin/env python3\n", "x86_64"),
            ("Script (interpreter-dependent)".to_string(), true)
        );

        // Minimal ELF x86_64 little-endian header (e_machine = 0x3E)
        let mut elf_x64 = [0u8; 24];
        elf_x64[0..4].copy_from_slice(b"\x7fELF");
        elf_x64[5] = 1; // LE
        elf_x64[18..20].copy_from_slice(&0x3Eu16.to_le_bytes());
        assert_eq!(
            inspect_binary_architecture_for_target(&elf_x64, "linux", "x86_64"),
            ("x86_64".to_string(), true)
        );
        assert_eq!(
            inspect_binary_architecture_for_target(&elf_x64, "linux", "aarch64"),
            ("x86_64".to_string(), false)
        );
        assert_eq!(
            inspect_binary_architecture_for_target(&elf_x64, "macos", "x86_64"),
            ("x86_64".to_string(), false)
        );

        // Thin Mach-O arm64 (0xCFFAEDFE, CPU_TYPE_ARM64 = 0x0100000C LE)
        let mut macho_arm64 = [0u8; 16];
        macho_arm64[0..4].copy_from_slice(&0xCFFA_EDFEu32.to_be_bytes());
        macho_arm64[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
        assert_eq!(
            inspect_binary_architecture_for_target(&macho_arm64, "macos", "aarch64"),
            ("arm64".to_string(), true)
        );
        assert_eq!(
            inspect_binary_architecture_for_target(&macho_arm64, "macos", "x86_64"),
            ("arm64".to_string(), false)
        );
        assert_eq!(
            inspect_binary_architecture_for_target(&macho_arm64, "linux", "aarch64"),
            ("arm64".to_string(), false)
        );
        assert_eq!(
            inspect_binary_architecture_for_target(b"not a valid binary", "linux", "x86_64"),
            ("Unknown".to_string(), false)
        );
    }

    #[test]
    fn diagnoses_live_binaries_and_formats_report() {
        let bins = MediaBinaries::discover();
        let tools = run_tool_diagnostics(&bins);
        assert_eq!(tools.len(), 17);
        assert!(tools.iter().any(|t| t.id == "libmpv"));
        assert!(tools.iter().any(|t| t.id == "mkvextract"));
        let models = run_model_diagnostics(&AppSettings::default(), &bins);
        assert_eq!(models.len(), 3);
        let report = format_diagnostics_report(&tools, &models);
        assert!(report.contains("[Tools]"));
        assert!(report.contains("[Models]"));
    }
}
