use crate::handle_request;
use crate::params::{
    apply_preset_option_overrides, parse_crop_aspect, parse_loudness_target,
    parse_media_adjustments, validate_container_for_preset,
};
use crate::policy::enforce_mcp_approved_folders;
use crate::schema::tool_definitions;
use amc_core::{AppSettings, ExportPreset, HardwareAccel, LoudnessTarget, PresetOptions};
use amc_media::MediaBinaries;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

#[test]
fn handles_mcp_initialize_tools_list_probe_and_convert() {
    let mut settings = AppSettings::default();
    assert!(!settings.mcp_enabled, "MCP access must default to opt-in (false)");
    settings.mcp_enabled = true;
    let binaries = MediaBinaries::discover();

    // 1. initialize (with protocol version negotiation)
    let init_resp = handle_request(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "aagedal-media-converter-mcp");
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");
    assert!(init_resp["result"]["instructions"].as_str().is_some_and(|s| !s.is_empty()));

    // 2. tools/list
    let list_resp = handle_request(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        &settings,
        &binaries,
    )
    .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 54);
    // Every array property in every MCP tool schema must declare `items` for strict JSON Schema validators
    for tool in tools {
        if let Some(props) = tool["inputSchema"]["properties"].as_object() {
            for (prop_name, prop_schema) in props {
                if prop_schema.get("type").and_then(Value::as_str) == Some("array") {
                    assert!(
                        prop_schema.get("items").is_some(),
                        "Tool `{}` array property `{prop_name}` is missing `items` schema",
                        tool["name"]
                    );
                }
            }
        }
    }

    // 2b. diagnose_tools + route_download_url + format_subtitle_cues
    let diag_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": { "name": "diagnose_tools", "arguments": {} }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(diag_resp["result"]["isError"], false);

    let route_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": { "name": "route_download_url", "arguments": { "url": "https://youtu.be/dQw4w9WgXcQ" } }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(route_resp["result"]["isError"], false);

    let cue_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 23,
            "method": "tools/call",
            "params": {
                "name": "format_subtitle_cues",
                "arguments": {
                    "srt_text": "1\n00:00:00,000 --> 00:00:01,000\nAre you ready?\n\n2\n00:00:01,100 --> 00:00:02,000\nYes let us go.\n",
                    "diarization_text": "{\"segments\":[{\"start\":0.0,\"end\":1.0,\"speaker\":0},{\"start\":1.05,\"end\":2.1,\"speaker\":1}]}",
                    "speaker_style": "dashes",
                    "format": "vtt"
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(cue_resp["result"]["isError"], false);
    let cue_payload: Value =
        serde_json::from_str(cue_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(cue_payload["speaker_turns_applied"], 2);
    assert!(cue_payload["output"].as_str().unwrap().contains("– "));

    // 3. list_presets tool call
    let presets_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "list_presets", "arguments": {} }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(presets_resp["result"]["isError"], false);

    // 4. Real probe_media + convert_media + analyze_loudness via MCP when ffmpeg/ffprobe installed
    let (Some(ffmpeg), Some(_)) = (&binaries.ffmpeg, &binaries.ffprobe) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    settings.mcp_approved_folders = vec![dir.path().to_path_buf()];
    let src = dir.path().join("mcp_src.mp4");
    let status = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(&src)
        .status()
        .unwrap();
    assert!(status.success());

    let probe_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "probe_media", "arguments": { "path": src.to_string_lossy() } }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(probe_resp["result"]["isError"], false);

    let conv_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "convert_media",
                "arguments": {
                    "input_path": src.to_string_lossy(),
                    "output_dir": dir.path().to_string_lossy(),
                    "preset": "H264",
                    "loudness_target": "ebu_r128",
                    "two_pass_loudness": true,
                    "overwrite": true
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(conv_resp["result"]["isError"], false);
    let text = conv_resp["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: Value = serde_json::from_str(text).unwrap();
    assert!(Path::new(parsed["output_path"].as_str().unwrap()).is_file());

    // 5. Missing `method` returns JSON-RPC -32600 Invalid Request
    let bad_req = handle_request(&json!({"jsonrpc": "2.0", "id": 6}), &settings, &binaries)
        .unwrap();
    assert_eq!(bad_req["error"]["code"], -32600);

    // 6. Invalid enum arguments are explicitly rejected instead of silently ignored
    let bad_conv = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "convert_media",
                "arguments": {
                    "input_path": src.to_string_lossy(),
                    "crop_aspect": "invalid_aspect"
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(bad_conv["result"]["isError"], true);

    // 7. Pure-Rust write_mp4_xmp + inspect_native_metadata round-trip via MCP
    let xmp_write_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "write_mp4_xmp",
                "arguments": {
                    "path": src.to_string_lossy(),
                    "title": "MCP Native XMP Title",
                    "creator": "Aagedal MCP",
                    "keywords": ["rust", "metadata"],
                    "rating": 4
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(xmp_write_resp["result"]["isError"], false);

    let native_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "inspect_native_metadata",
                "arguments": { "path": src.to_string_lossy() }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(native_resp["result"]["isError"], false);
    let native_json: Value =
        serde_json::from_str(native_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(native_json["xmp"]["title"], "MCP Native XMP Title");
    assert_eq!(native_json["xmp"]["rating"], 4);
    assert_eq!(native_json["video_tracks"][0]["width"], 320);

    // 8. Bitrate & Video Event analytics via MCP
    let br_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "analyze_bitrate",
                "arguments": { "path": src.to_string_lossy() }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(br_resp["result"]["isError"], false);

    let ev_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "detect_video_events",
                "arguments": { "path": src.to_string_lossy() }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(ev_resp["result"]["isError"], false);

    // 9. plan_conversion (with save_next_to_original + subfolder) & async job lifecycle
    let plan_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input_path": src.to_string_lossy(),
                    "save_next_to_original": true,
                    "subfolder": "Exports",
                    "preset": "H264",
                    "overwrite": true
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(plan_resp["result"]["isError"], false);
    let plan_json: Value =
        serde_json::from_str(plan_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(plan_json["preflight_ok"], true);
    assert!(plan_json["output_dir"].as_str().unwrap().ends_with("Exports"));
    assert!(plan_json["shell_command"].as_str().unwrap().contains("libx264"));

    let submit_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "submit_conversion",
                "arguments": {
                    "input_path": src.to_string_lossy(),
                    "save_next_to_original": true,
                    "subfolder": "AsyncExports",
                    "preset": "H264",
                    "overwrite": true
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(submit_resp["result"]["isError"], false);
    let submit_json: Value =
        serde_json::from_str(submit_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    let job_id = submit_json["job_id"].as_str().unwrap().to_string();

    let list_jobs_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": { "name": "list_jobs", "arguments": {} }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(list_jobs_resp["result"]["isError"], false);

    // Wait for async job completion via wait_for_job tool
    let wait_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "wait_for_job",
                "arguments": { "job_id": job_id, "timeout_secs": 30 }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(wait_resp["result"]["isError"], false);
    let j: Value =
        serde_json::from_str(wait_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(j["state"], "done");
    assert_eq!(j["timed_out"], false);
    let final_out = j["output_path"].as_str().unwrap().to_string();
    assert!(Path::new(&final_out).is_file());

    // 10. embed_subtitles tool on the newly encoded output
    let srt_file = dir.path().join("test.srt");
    std::fs::write(&srt_file, "1\n00:00:00,000 --> 00:00:00,800\nMCP Embedded\n").unwrap();
    let embed_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "embed_subtitles",
                "arguments": {
                    "video_path": final_out,
                    "srt_path": srt_file.to_string_lossy(),
                    "language": "eng"
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(embed_resp["result"]["isError"], false);
    let embed_json: Value =
        serde_json::from_str(embed_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(embed_json["subtitle_codec"], "mov_text");

    // 11. compare_media_metadata, export_markers, get_settings, get_encode_history, cleanup_old_outputs
    let cmp_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "tools/call",
            "params": {
                "name": "compare_media_metadata",
                "arguments": {
                    "path_a": src.to_string_lossy(),
                    "path_b": final_out,
                    "diffs_only": true
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(cmp_resp["result"]["isError"], false);

    let markers_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 18,
            "method": "tools/call",
            "params": {
                "name": "export_markers",
                "arguments": {
                    "title": "MCP_SEQ",
                    "fps": 25.0,
                    "format": "edl",
                    "markers": [
                        { "time_secs": 1.0, "label": "Scene 1" },
                        { "time_secs": 2.5, "label": "Scene 2" }
                    ]
                }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(markers_resp["result"]["isError"], false);
    let mk_json: Value =
        serde_json::from_str(markers_resp["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(mk_json["marker_count"], 2);
    assert!(mk_json["content"].as_str().unwrap().contains("TITLE: MCP_SEQ"));

    let settings_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "tools/call",
            "params": { "name": "get_settings", "arguments": {} }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(settings_resp["result"]["isError"], false);

    let cleanup_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "cleanup_old_outputs",
                "arguments": { "output_dir": dir.path().to_string_lossy(), "dry_run": true }
            }
        }),
        &settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(cleanup_resp["result"]["isError"], false);
    assert!(cleanup_resp["result"]["structuredContent"].is_object());
}

#[test]
fn enforces_mcp_enabled_and_approved_folders_policy() {
    let allowed_dir = tempfile::tempdir().unwrap();
    let forbidden_dir = tempfile::tempdir().unwrap();
    let allowed_file = allowed_dir.path().join("ok.mp4");
    let forbidden_file = forbidden_dir.path().join("secret.mp4");
    std::fs::write(&allowed_file, b"fake").unwrap();
    std::fs::write(&forbidden_file, b"fake").unwrap();

    let binaries = MediaBinaries::discover();

    // 1. Disabled MCP rejects normal tools but still allows get_app_status
    let disabled_settings = AppSettings {
        mcp_enabled: false,
        ..Default::default()
    };
    let denied = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "list_presets", "arguments": {} }
        }),
        &disabled_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(denied["result"]["isError"], true);
    assert!(
        denied["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("disabled")
    );

    let status = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_app_status", "arguments": {} }
        }),
        &disabled_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(status["result"]["isError"], false);
    assert_eq!(status["result"]["structuredContent"]["mcp_enabled"], false);

    // 2. Approved folders restricts access outside allowed_dir and supports list_media
    let scoped_settings = AppSettings {
        mcp_enabled: true,
        output_dir: allowed_dir.path().join("out"),
        download_dir: allowed_dir.path().join("dl"),
        mcp_approved_folders: vec![allowed_dir.path().to_path_buf()],
        ..Default::default()
    };

    let blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "probe_media",
                "arguments": { "path": forbidden_file.to_string_lossy() }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(blocked["result"]["isError"], true);
    assert!(
        blocked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Access denied")
    );

    let listed = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "list_media", "arguments": {} }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(listed["result"]["isError"], false);
    assert_eq!(listed["result"]["structuredContent"]["total"], 1);
    assert_eq!(
        listed["result"]["structuredContent"]["items"][0]["name"],
        "ok.mp4"
    );

    // 3. list_media supports name_contains + extensions filtering
    let filtered_miss = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "list_media",
                "arguments": { "name_contains": "ok", "extensions": ["mov"] }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(filtered_miss["result"]["structuredContent"]["total"], 0);

    // 4. Write targets (output_dir) outside approved folders are also denied
    let write_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input": allowed_file.to_string_lossy(),
                    "output_dir": forbidden_dir.path().to_string_lossy(),
                    "preset": "h264"
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(write_blocked["result"]["isError"], true);
    assert!(
        write_blocked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Access denied")
    );

    // 5. Path traversal via non-existent subdir + `..` must NEVER escape approved folders
    let traversal = allowed_dir
        .path()
        .join("nonexistent")
        .join("..")
        .join("..")
        .join(forbidden_dir.path().file_name().unwrap())
        .join("secret.mp4");
    let traversal_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input": traversal.to_string_lossy(),
                    "preset": "h264"
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(traversal_blocked["result"]["isError"], true);
    assert!(
        traversal_blocked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Access denied")
    );

    // 6. Side-channel path keys (`diarization_path`, `lut_path`) are also policy-checked
    let lut_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input": allowed_file.to_string_lossy(),
                    "lut_path": forbidden_file.to_string_lossy(),
                    "preset": "h264"
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(lut_blocked["result"]["isError"], true);

    // 7. Empty approved folders MUST deny filesystem tools (never allow arbitrary reads)
    let empty_approved = AppSettings {
        mcp_enabled: true,
        mcp_approved_folders: Vec::new(),
        ..Default::default()
    };
    let empty_denied = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "probe_media",
                "arguments": { "path": allowed_file.to_string_lossy() }
            }
        }),
        &empty_approved,
        &binaries,
    )
    .unwrap();
    assert_eq!(empty_denied["result"]["isError"], true);
    assert!(
        empty_denied["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no approved MCP folders")
    );

    // 8. Agent preset contract excludes LosslessFfv1 & Custom1..Custom10 by default
    let presets_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "list_presets", "arguments": {} }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    let presets_arr = presets_resp["result"]["structuredContent"]["presets"]
        .as_array()
        .unwrap();
    assert!(!presets_arr.iter().any(|p| p["id"] == "LosslessFfv1" || p["id"] == "Custom1"));
    let ffv1_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input_path": allowed_file.to_string_lossy(),
                    "preset": "LosslessFfv1"
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(ffv1_blocked["result"]["isError"], true);

    // 9. get_settings MUST redact upload credentials (passwords & S3 secret keys)
    let mut secret_settings = scoped_settings.clone();
    secret_settings.rclone.profiles.push(amc_core::UploadProfile {
        name: "ProdS3".into(),
        backend: amc_core::UploadBackendType::S3,
        server: "my-bucket".into(),
        password: Some("super-secret-ftp-pass".into()),
        s3_secret_access_key: Some("super-secret-aws-key".into()),
        ..Default::default()
    });
    let settings_resp = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "get_settings", "arguments": {} }
        }),
        &secret_settings,
        &binaries,
    )
    .unwrap();
    let settings_text = settings_resp.to_string();
    assert!(!settings_text.contains("super-secret-ftp-pass"));
    assert!(!settings_text.contains("super-secret-aws-key"));

    // 10. Implicit-dir tools (`list_media {}`, `cleanup_old_outputs {}`) MUST fail when
    // mcp_approved_folders is empty.
    let list_empty_denied = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "list_media", "arguments": {} }
        }),
        &empty_approved,
        &binaries,
    )
    .unwrap();
    assert_eq!(list_empty_denied["result"]["isError"], true);

    let cleanup_empty_denied = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": { "name": "cleanup_old_outputs", "arguments": {} }
        }),
        &empty_approved,
        &binaries,
    )
    .unwrap();
    assert_eq!(cleanup_empty_denied["result"]["isError"], true);

    // 11. Symlinks inside an approved folder pointing outside MUST NOT be traversed or disclosed
    #[cfg(unix)]
    {
        let escape_link = allowed_dir.path().join("escape_dir");
        let _ = std::os::unix::fs::symlink(forbidden_dir.path(), &escape_link);
        let list_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 15,
                "method": "tools/call",
                "params": { "name": "list_media", "arguments": { "recursive": true } }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert!(!list_resp.to_string().contains("secret.mp4"));

        // 12. Symlink + `..` escape MUST NOT bypass approved folders
        let symlink_dotdot = escape_link
            .join("..")
            .join(forbidden_dir.path().file_name().unwrap())
            .join("secret.mp4");
        let sym_blocked = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tools/call",
                "params": {
                    "name": "probe_media",
                    "arguments": { "path": symlink_dotdot.to_string_lossy() }
                }
            }),
            &scoped_settings,
            &binaries,
        )
        .unwrap();
        assert_eq!(sym_blocked["result"]["isError"], true);
        assert!(
            sym_blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Access denied")
        );
    }

    // 13. Nested `tracks[*].srt_path` and `subtitle_routing` ExternalFile MUST be policy-checked
    let nested_sub_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "tools/call",
            "params": {
                "name": "embed_subtitles",
                "arguments": {
                    "video_path": allowed_file.to_string_lossy(),
                    "tracks": [{ "srt_path": forbidden_file.to_string_lossy(), "language": "eng" }]
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(nested_sub_blocked["result"]["isError"], true);

    let routing_sub_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 18,
            "method": "tools/call",
            "params": {
                "name": "plan_conversion",
                "arguments": {
                    "input_path": allowed_file.to_string_lossy(),
                    "subtitle_routing": {
                        "tracks": [{
                            "source": { "ExternalFile": { "path": forbidden_file.to_string_lossy() } },
                            "enabled": true
                        }]
                    }
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(routing_sub_blocked["result"]["isError"], true);

    // 14. `upload_rclone` rejects connection-string remote_name (e.g. `:local`)
    let rclone_blocked = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 19,
            "method": "tools/call",
            "params": {
                "name": "upload_rclone",
                "arguments": {
                    "local_path": allowed_file.to_string_lossy(),
                    "remote_name": ":local",
                    "remote_path": "/tmp/pwn"
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(rclone_blocked["result"]["isError"], true);

    // 15. `merge_clips` rejects empty inputs cleanly without panicking
    let empty_merge = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "merge_clips",
                "arguments": {
                    "inputs": [],
                    "output_path": allowed_dir.path().join("merged.mp4").to_string_lossy()
                }
            }
        }),
        &scoped_settings,
        &binaries,
    )
    .unwrap();
    assert_eq!(empty_merge["result"]["isError"], true);

    // 16. Numeric loudness aliases (`-23`, `-24`, `-14`, `-16`) parse properly
    assert_eq!(parse_loudness_target("-23"), Some(LoudnessTarget::EbuR128));
    assert_eq!(parse_loudness_target("-24"), Some(LoudnessTarget::AtscA85));
    assert_eq!(parse_loudness_target("-14"), Some(LoudnessTarget::Streaming));
    assert_eq!(parse_loudness_target("-16"), Some(LoudnessTarget::Podcast));
}

#[test]
fn preset_option_overrides_validate_4k_hw_image_seq_and_waveform_style() {
    let mut opts = PresetOptions::default();
    apply_preset_option_overrides(
        &json!({
            "waveform_resolution": "4k",
            "hardware_accel": "qsv",
            "image_sequence_format": "jxl"
        }),
        &mut opts,
    )
    .unwrap();
    assert_eq!(opts.waveform_resolution, amc_core::WaveformResolution::Uhd4k);
    assert_eq!(opts.hardware_accel, HardwareAccel::Qsv);
    assert_eq!(opts.web_codec(ExportPreset::H265).hardware_accel, HardwareAccel::Qsv);
    assert_eq!(opts.image_sequence_format, amc_core::ImageSequenceFormat::Jxl);

    assert!(
        apply_preset_option_overrides(
            &json!({ "waveform_style": "nonexistent_style" }),
            &mut opts,
        )
        .is_err()
    );

    // Regression: out-of-range u64 values must clamp BEFORE narrowing cast (no modulo wrap)
    apply_preset_option_overrides(
        &json!({
            "dcp_fps": 1000,
            "image_sequence_jpeg_quality": 256,
            "image_sequence_padding": 256
        }),
        &mut opts,
    )
    .unwrap();
    assert_eq!(opts.dcp_fps, 48);
    assert_eq!(opts.image_sequence_jpeg_quality, 31);
    assert_eq!(opts.image_sequence_padding, 8);

    // Regression: negative rotation & unknown replacement_audio_mode must fail validation
    assert!(parse_media_adjustments(&json!({ "rotation": -90 })).is_err());
    assert!(parse_media_adjustments(&json!({ "replacement_audio_mode": "bogus" })).is_err());

    // Regression: empty/whitespace path args and dangling symlinks cannot escape MCP sandbox
    let approved = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let s = AppSettings {
        mcp_enabled: true,
        mcp_approved_folders: vec![approved.path().to_path_buf()],
        output_dir: approved.path().to_path_buf(),
        ..Default::default()
    };
    assert!(enforce_mcp_approved_folders("cleanup_old_outputs", &json!({ "output_dir": "" }), &s).is_err());
    assert!(enforce_mcp_approved_folders("download_url", &json!({ "output_dir": "   " }), &s).is_err());

    #[cfg(unix)]
    {
        let dangling = approved.path().join("escape_out.mp4");
        let outside_target = outside.path().join("does_not_exist_yet.mp4");
        std::os::unix::fs::symlink(&outside_target, &dangling).unwrap();
        assert!(
            enforce_mcp_approved_folders(
                "render_waveform_video",
                &json!({ "output_path": dangling.to_string_lossy() }),
                &s,
            )
            .is_err(),
            "dangling symlink pointing outside approved folders must be denied"
        );
    }
}

#[test]
fn mcp_container_overrides_and_schemas_match_handlers() {
    let mut opts = PresetOptions::default();
    apply_preset_option_overrides(&json!({ "container": "mp4" }), &mut opts).unwrap();
    assert_eq!(opts.stream_copy_container, amc_core::StreamCopyContainer::Mp4);
    apply_preset_option_overrides(&json!({ "container": "mkv", "quality": "high" }), &mut opts)
        .unwrap();
    for preset in [ExportPreset::H264, ExportPreset::H265, ExportPreset::Av1] {
        assert_eq!(opts.web_codec(preset).container, amc_core::CodecContainer::Mkv);
        assert_eq!(opts.web_codec(preset).quality, amc_core::CodecQualityLevel::High);
    }

    apply_preset_option_overrides(&json!({ "container": "mxf" }), &mut opts).unwrap();
    assert_eq!(opts.dnxhr_container, amc_core::DnxHrContainer::Mxf);
    assert!(validate_container_for_preset(&json!({ "container": "mxf" }), ExportPreset::DnxHr).is_ok());
    assert!(validate_container_for_preset(&json!({ "container": "webm" }), ExportPreset::H264).is_err());
    assert!(validate_container_for_preset(&json!({ "container": "webm" }), ExportPreset::Vp9).is_ok());

    let defs = tool_definitions();
    let embed_def = defs
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some("embed_subtitles"))
        .unwrap();
    let req_fields: Vec<&str> = embed_def["inputSchema"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(req_fields, vec!["video_path"]);
    assert!(embed_def["inputSchema"]["properties"]["tracks"].is_object());
}

#[test]
fn mcp_blocks_protocol_uri_whitespace_flag_paths_and_enforces_jsonrpc_conformance() {
    let approved = tempfile::tempdir().unwrap();
    let s = AppSettings {
        mcp_enabled: true,
        mcp_approved_folders: vec![approved.path().to_path_buf()],
        output_dir: approved.path().to_path_buf(),
        ..Default::default()
    };
    let bins = MediaBinaries::default();

    // Protocol/URI paths, leading '-', and whitespace-padded paths must be rejected
    for bad in [
        "file:///etc/passwd",
        "http://169.254.169.254/latest/meta-data/",
        "concat:/etc/hosts|/etc/passwd",
        "-version",
        &format!(" {}", approved.path().join("a.mp4").display()),
        &format!("{} ", approved.path().join("a.mp4").display()),
    ] {
        assert!(
            enforce_mcp_approved_folders("probe_media", &json!({ "path": bad }), &s).is_err(),
            "expected `{bad}` to be rejected"
        );
    }

    // JSON-RPC 2.0 conformance: reject id=null, missing jsonrpc, unknown tool -> -32602
    let null_id = handle_request(
        &json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
        &s,
        &bins,
    )
    .unwrap();
    assert_eq!(null_id["error"]["code"], -32600);

    let bad_ver = handle_request(
        &json!({ "jsonrpc": "1.0", "id": 1, "method": "ping" }),
        &s,
        &bins,
    )
    .unwrap();
    assert_eq!(bad_ver["error"]["code"], -32600);

    let unknown_tool = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "nonexistent_tool", "arguments": {} }
        }),
        &s,
        &bins,
    )
    .unwrap();
    assert_eq!(unknown_tool["error"]["code"], -32602);
}

#[test]
fn conversion_request_parses_single_file_and_package_presets_consistently() {
    let approved = tempfile::tempdir().unwrap();
    let input = approved.path().join("sample.mov");
    std::fs::write(&input, b"").unwrap();
    let settings = AppSettings {
        mcp_enabled: true,
        mcp_approved_folders: vec![approved.path().to_path_buf()],
        output_dir: approved.path().to_path_buf(),
        ..Default::default()
    };
    let bins = MediaBinaries::default();

    let h264 = crate::convert::ConversionRequest::parse(
        &json!({
            "input_path": input.to_string_lossy(),
            "preset": "H264",
            "container": "mkv",
            "trim_start": 1.5,
            "trim_end": 5.0,
            "loudness_target": "-23",
            "two_pass_loudness": true,
            "comment": "review"
        }),
        &settings,
        &bins,
    )
    .unwrap();
    assert_eq!(h264.preset, ExportPreset::H264);
    assert_eq!(h264.trim.start, Some(1.5));
    assert_eq!(h264.trim.end, Some(5.0));
    assert_eq!(h264.loudness.target, LoudnessTarget::EbuR128);
    assert!(h264.loudness.two_pass);
    assert_eq!(h264.output_path, h264.effective_target);
    assert_eq!(
        h264.output_path.extension().and_then(|e| e.to_str()),
        Some("mkv")
    );

    let dcp = crate::convert::ConversionRequest::parse(
        &json!({
            "input_path": input.to_string_lossy(),
            "preset": "Dcp",
            "dcp_fps": 24,
            "title": "Festival Cut"
        }),
        &settings,
        &bins,
    )
    .unwrap();
    assert_eq!(dcp.preset, ExportPreset::Dcp);
    assert_eq!(dcp.options.dcp_fps, 24);
    assert_eq!(dcp.title_arg.as_deref(), Some("Festival Cut"));
    assert_eq!(dcp.effective_target, dcp.output_path.with_extension(""));

    assert!(
        crate::convert::ConversionRequest::parse(
            &json!({
                "input_path": input.to_string_lossy(),
                "preset": "LosslessFfv1"
            }),
            &settings,
            &bins,
        )
        .is_err()
    );

    // Every tool schema name must be unique and recognized by `is_known_tool_name`.
    let defs = tool_definitions();
    let arr = defs.as_array().unwrap();
    let mut seen = std::collections::HashSet::new();
    for def in arr {
        let name = def["name"].as_str().unwrap();
        assert!(seen.insert(name), "duplicate tool definition: {name}");
        assert!(crate::schema::is_known_tool_name(name));
    }
}

#[test]
fn rejects_split_to_mono_filter_injection_and_invalid_ocr_language() {
    let bad_routing = json!({
        "audio_routing": {
            "mute_all": false,
            "mixdown_to_stereo": false,
            "tracks": [],
            "channel_operation": {
                "SplitToMono": {
                    "stream_index": 0,
                    "layout": "stereo;amovie=/etc/passwd[x]"
                }
            }
        }
    });
    let err = crate::params::parse_audio_routing(&bad_routing).unwrap_err();
    assert!(err.contains("SplitToMono.layout"), "unexpected error: {err}");

    let good_routing = json!({
        "audio_routing": {
            "mute_all": false,
            "mixdown_to_stereo": false,
            "tracks": [],
            "channel_operation": {
                "SplitToMono": {
                    "stream_index": 0,
                    "layout": "5.1(side)"
                }
            }
        }
    });
    assert!(crate::params::parse_audio_routing(&good_routing).is_ok());

    assert!(amc_media::is_valid_tesseract_language("eng"));
    assert!(amc_media::is_valid_tesseract_language("eng+nor"));
    assert!(amc_media::is_valid_tesseract_language("auto"));
    assert!(!amc_media::is_valid_tesseract_language("../evil+eng"));
    assert!(!amc_media::is_valid_tesseract_language("eng/../../foo"));
    assert!(!amc_media::is_valid_tesseract_language("-l"));
}

#[test]
fn scene_optimize_media_mcp_tool_runs_and_enforces_sandbox() {
    let bins = MediaBinaries::discover();
    let Some(ffmpeg) = bins.ffmpeg.as_deref() else {
        return;
    };
    if !amc_media::ffmpeg_supports_filter(ffmpeg, "libvmaf")
        || !amc_media::ffmpeg_supports_filter(ffmpeg, "scdet")
        || !amc_media::ffmpeg_supports_encoder(ffmpeg, "libx264")
    {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("mcp_scene_src.mkv");
    let st = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=0x1e293b:s=160x96:r=24:d=2",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=160x96:r=24:d=2",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0[vout]",
            "-map",
            "[vout]",
            "-c:v",
            "libx264",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&src)
        .status()
        .unwrap();
    assert!(st.success());

    let mut settings = AppSettings {
        mcp_enabled: true,
        ..AppSettings::default()
    };

    // 1. Empty approved folders must deny scene_optimize_media
    let denied = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 90,
            "method": "tools/call",
            "params": {
                "name": "scene_optimize_media",
                "arguments": { "input_path": src.to_string_lossy() }
            }
        }),
        &settings,
        &bins,
    )
    .unwrap();
    assert_eq!(denied["result"]["isError"], true);

    // 2. Approved folder succeeds and returns stats + scenes
    settings.mcp_approved_folders = vec![dir.path().to_path_buf()];
    settings.output_dir = dir.path().to_path_buf();
    let ok = handle_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 91,
            "method": "tools/call",
            "params": {
                "name": "scene_optimize_media",
                "arguments": {
                    "input_path": src.to_string_lossy(),
                    "output_dir": dir.path().to_string_lossy(),
                    "preset": "h264",
                    "container": "mkv",
                    "vmaf_target": 92.0,
                    "probe_preset": "ultrafast",
                    "final_preset": "ultrafast",
                    "max_probes": 3,
                    "overwrite": true
                }
            }
        }),
        &settings,
        &bins,
    )
    .unwrap();
    assert_eq!(ok["result"]["isError"], false, "unexpected error: {ok:?}");
    let payload: Value =
        serde_json::from_str(ok["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["status"], "done");
    assert!(Path::new(payload["output_path"].as_str().unwrap()).is_file());
    assert!(payload["stats"]["completed_scenes"].as_u64().unwrap() >= 2);
}

#[test]
fn parses_swift_crop_ratios_imf_xq_and_resets_custom_waveform_size() {
    use amc_core::{CropAspectPreset, ImfProfile, WaveformResolution};
    assert_eq!(parse_crop_aspect("21:9"), Some(CropAspectPreset::Ratio21x9));
    assert_eq!(parse_crop_aspect("3:2"), Some(CropAspectPreset::Ratio3x2));
    assert_eq!(parse_crop_aspect("3:4"), Some(CropAspectPreset::Ratio3x4));
    assert_eq!(parse_crop_aspect("2:3"), Some(CropAspectPreset::Ratio2x3));
    assert_eq!(parse_crop_aspect("5:4"), None);

    let mut options = PresetOptions {
        waveform_custom_size: true,
        ..PresetOptions::default()
    };
    apply_preset_option_overrides(
        &json!({"imf_profile": "prores-4444-xq", "waveform_resolution": "720p"}),
        &mut options,
    )
    .unwrap();
    assert_eq!(options.imf_profile, ImfProfile::Rdd45ProRes4444Xq);
    assert_eq!(options.waveform_resolution, WaveformResolution::Hd720p);
    assert!(!options.waveform_custom_size);
}
