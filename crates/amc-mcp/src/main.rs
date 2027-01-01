#![recursion_limit = "512"]

mod convert;
mod jobs;
mod params;
mod policy;
mod schema;
mod tools;

#[cfg(test)]
mod tests;

use amc_core::AppSettings;
use amc_media::MediaBinaries;
use jobs::{cancel_owned_active_jobs, server_shutdown_flag, wait_for_owned_jobs_shutdown};
use policy::enforce_mcp_approved_folders;
use schema::{is_known_tool_name, tool_definitions};
use serde_json::{Value, json};
use std::io::{self, BufRead, Stdout, Write};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tools::dispatch_tool;

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
const MAX_CONCURRENT_BLOCKING_REQUESTS: usize = 16;

fn execute_and_write_response(
    req: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
    stdout: &Mutex<Stdout>,
    panic_label: &str,
) {
    let req_id = req.get("id").cloned();
    let resp_opt = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle_request(req, settings, binaries)
    })) {
        Ok(r) => r,
        Err(_) => req_id.map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32603,
                    "message": format!("Internal server error: {panic_label}")
                }
            })
        }),
    };
    if let Some(resp) = resp_opt
        && let Ok(mut out) = stdout.lock()
    {
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = Arc::new(Mutex::new(io::stdout()));
    let mut active_handlers: Vec<std::thread::JoinHandle<()>> = Vec::new();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {err}") }
                });
                if let Ok(mut out) = stdout.lock() {
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
                continue;
            }
        };

        // Reload settings per request so GUI changes to `mcp_enabled` or
        // `mcp_approved_folders` take effect immediately without restarting.
        let mut settings = AppSettings::load();
        let binaries = MediaBinaries::discover_from_settings(&settings);
        let tool_name = req
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str);
        // Upload secrets live in the desktop keyring; only an upload needs them.
        if req.get("method").and_then(Value::as_str) == Some("tools/call")
            && tool_name == Some("upload_rclone")
        {
            for (profile, err) in amc_media::hydrate_upload_secrets(&mut settings.rclone) {
                eprintln!("Upload profile {profile}: couldn't read its secret from the keyring: {err}");
            }
        }

        // Dispatch potentially long-running `tools/call` requests on worker threads so
        // `ping`, `get_job`, `list_jobs`, and `cancel_job` stay responsive during long waits.
        let is_blocking_tool = req.get("method").and_then(Value::as_str) == Some("tools/call")
            && !matches!(
                tool_name,
                Some("get_job" | "list_jobs" | "cancel_job" | "get_app_status" | "get_settings")
            );
        if is_blocking_tool {
            active_handlers.retain(|h| !h.is_finished());
            if active_handlers.len() >= MAX_CONCURRENT_BLOCKING_REQUESTS {
                if let Some(id) = req.get("id").cloned()
                    && let Ok(mut out) = stdout.lock()
                {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32001,
                            "message": format!(
                                "Server busy: too many concurrent blocking tool calls (limit {MAX_CONCURRENT_BLOCKING_REQUESTS})."
                            )
                        }
                    });
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
                continue;
            }
            let stdout_w = stdout.clone();
            active_handlers.push(std::thread::spawn(move || {
                execute_and_write_response(
                    &req,
                    &settings,
                    &binaries,
                    &stdout_w,
                    "tool worker panicked",
                );
            }));
        } else {
            execute_and_write_response(
                &req,
                &settings,
                &binaries,
                &stdout,
                "request handler panicked",
            );
        }
    }

    // Signal server shutdown and cancel active background jobs BEFORE joining worker threads
    // so `wait_for_job` and synchronous FFmpeg/AVM/BMX calls abort promptly on client EOF.
    server_shutdown_flag().store(true, Ordering::Release);
    let mut had_active = cancel_owned_active_jobs();
    for handle in active_handlers {
        let _ = handle.join();
    }
    // Re-scan jobs after joining active request handlers in case a concurrent submit raced with EOF.
    had_active |= cancel_owned_active_jobs();
    if had_active {
        wait_for_owned_jobs_shutdown(std::time::Duration::from_secs(2));
    }
}

pub fn handle_request(
    req: &Value,
    settings: &AppSettings,
    binaries: &MediaBinaries,
) -> Option<Value> {
    if !req.is_object() {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: expected JSON object" }
        }));
    }
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        let safe_id = req
            .get("id")
            .filter(|v| v.is_string() || v.is_i64() || v.is_u64())
            .cloned()
            .unwrap_or(Value::Null);
        return Some(json!({
            "jsonrpc": "2.0",
            "id": safe_id,
            "error": { "code": -32600, "message": "Invalid Request: `jsonrpc` must be \"2.0\"" }
        }));
    }
    if let Some(raw_id) = req.get("id")
        && !(raw_id.is_string() || raw_id.is_i64() || raw_id.is_u64())
    {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: `id` must be a string or integer (null is not allowed)" }
        }));
    }

    let method_opt = req.get("method").and_then(Value::as_str);
    let id = req.get("id").cloned();

    let Some(method) = method_opt else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": -32600, "message": "Invalid Request: missing `method`" }
        }));
    };

    // JSON-RPC notifications have no `id` and expect no response.
    let id = id?;

    let result = match method {
        "initialize" => {
            let requested = req
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str);
            let negotiated = requested
                .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            Ok(json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "aagedal-media-converter-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "Use `get_app_status` to check approved folders and available binaries, `list_media` to browse media files, `probe_media`/`inspect_media` to inspect streams, `plan_conversion` to preview output paths and FFmpeg commands, and `submit_conversion` + `wait_for_job` for non-blocking encodes."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let Some(params) = req.get("params").filter(|p| p.is_object()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid params: expected `params` object" }
                }));
            };
            let Some(tool_name) = params
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": "Invalid params: missing string `params.name`" }
                }));
            };
            let args = match params.get("arguments") {
                None => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Invalid params: `params.arguments` must be an object" }
                    }));
                }
            };
            if !is_known_tool_name(tool_name) {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32602, "message": format!("Unknown tool: {tool_name}") }
                }));
            }
            let dispatch_result = if !settings.mcp_enabled && tool_name != "get_app_status" {
                Err(
                    "Local MCP agent access is disabled in Aagedal Media Converter (Settings -> Agent / MCP)."
                        .to_string(),
                )
            } else {
                match enforce_mcp_approved_folders(tool_name, &args, settings) {
                    Err(msg) => Err(msg),
                    Ok(sanitized_args) => dispatch_tool(tool_name, &sanitized_args, settings, binaries),
                }
            };
            match dispatch_result {
                Ok(payload) => {
                    let mut result_obj = json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
                        }],
                        "isError": false
                    });
                    if payload.is_object() {
                        result_obj["structuredContent"] = payload;
                    }
                    Ok(result_obj)
                }
                Err(err) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": err
                    }],
                    "isError": true
                })),
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": res
        }),
        Err((code, msg)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        }),
    })
}
