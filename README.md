<img src="assets/icon.svg" width="64" height="64" alt="">

# Aagedal Media Converter 5.0 (Rust + GPUI)

Cross-platform Rust + [GPUI](https://www.gpui.rs/) (`gpui-kit`) rewrite of [Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter), targeting **Linux (Wayland/Vulkan)** and **macOS (Metal)**.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate layout and completed M0–M5 roadmap.

## Workspace Structure

- `crates/amc-metadata` — Pure-Rust, zero-subprocess media metadata library (Rust port of [`SwiftMediaMetadata`](https://github.com/aagedal/SwiftMediaMetadata)): container magic detection (`MP4`, `MOV`, `BRAW`, `R3D`, `N-RAW`, `CRM`, `MXF`, `MKV`, `WebM`, `AVI`, `JPEG`, `PNG`, `TIFF`, `DNG`, etc.), JUMBF + RFC 8949 CBOR + COSE C2PA Content Credentials parser, Sony NonRealTimeMeta (RDD-18) camera & ASC CDL XML parser, EXIF/TIFF IFD reader, XMP packet reader/writer, stream-safe ISO-BMFF (MP4/MOV) reader & atomic lossless XMP writer, and stream-safe EBML Matroska/WebM reader.
- `crates/amc-core` — Pure domain models: 22 built-in (including experimental AV2) + 10 custom export presets, FFmpeg command builder with POSIX shell quoting, `-progress` parser, user-facing FFmpeg/AVM/wrapper error diagnostics (`extract_ffmpeg_error_reason`), queue state machine, trim/crop/picture & sound adjustments/audio routing, `KeyframeIndex` (lossless Stream Copy trim snapping & GOP queries), customizable `ShortcutMap` (`.amckeys` import/export across Main/Preview/Fullscreen scopes), EBU R128 loudness normalization, analytics parsers (LUFS/silence/PSNR/XPSNR/SSIM/VMAF/SSIMULACRA2/bitrate/audio peaks/stereo phase/video events) + JSON/Markdown/HTML SVG-chart report export, merge/stitching timeline with `ConformanceTarget` smart conformance analysis & EDL/CSV/FCPXML/FFmpeg-chapter marker exports, metadata/timecode editor + `CommentSettings` date-tag formatting, sidecars & HTML/text reports, subtitles + pure-Rust Blu-ray PGS (`.sup`) & DVD VOBSUB (`.idx`/`.sub`) bitmap subtitle parsers, Whisper SRT/VTT/TXT with CJK/Latin `TranscriptScript` line wrapping, still-frame screenshot settings, stereo dBFS audio meter envelopes & pure-Rust 24-band radix-2 FFT `AudioFrequencyAnalyzer`, pure-Rust 7-style BGRA native waveform visualizer (`Capsules`, `Bars`, `Wire`, `Halo`, `Orb`, `Ridgeline`, `LedMeter`), pure-Rust AV2 command planner + IVF parser/concatenator + streaming EBML Matroska (`.mkv`) muxer, yt-dlp download history & scheduler, rclone config & FileZilla XML import, Image Sequences, BT.1886 → DCI X'Y'Z' 3D `.cube` LUT color conversion, pure-Rust SMPTE ST 377-1 MXF essence + J2K codestream inspector, SMPTE DCP validator & IMF importer/manifests (RFC 3174 SHA-1), broadcast MXF MCA audio labels + MPEG-2 open-GOP `temporal_reference` patcher + MXF index temporal offset writer + Stream Copy B-frame clean end-cut planner, encode history/statistics & last session restore, filename templates, preview cache cleanup policies, and TOML/JSON settings snapshots.
- `crates/amc-media` — Subprocess orchestration & media engine: binary discovery (`ffmpeg`, `ffprobe`, `raw2bmx`, `bmxtranswrap`, `mxf2raw`, `mpv`, `yt-dlp`, `whisper-cli`, `rclone`, `tesseract`, `avmenc`, `avmdec`, `ssimulacra2_rs`) & FFmpeg encoder/filter capability probing (`probe_ffmpeg_capabilities`), `ffprobe` + `mxf2raw` + `amc-metadata` (C2PA / Sony NRT / XMP) prober with pure-Rust fallback, fast packet-level I-frame keyframe scanner (`probe_keyframes`), PNG thumbnail/filmstrip/waveform/still-frame screenshot/audio-meter/FFT-spectrum extractors, streaming native BGRA waveform video renderer (`render_native_waveform_video` with dark MP4 or transparent ProRes 4444 alpha), experimental AV2 `ffmpeg (y4m) | avmenc` single & parallel chunked runner (`run_av2_conversion`) with IVF concatenation & Matroska muxing, FFmpeg batch runner with 2-pass loudness + `bmxtranswrap` broadcast MXF rewrapping (with `--track-mca-labels` & MPEG-2 open-GOP renumbering) + clean Stream Copy end-cut analysis + preflight checks + managed preview cache cleanup + cross-platform system sleep prevention (`systemd-inhibit`/`caffeinate`) + desktop completion notifications + cancellation, dynamic `libmpv` FFI player (`MPV_RENDER_API_TYPE_SW`) with mute & volume control, persistent watch folder scanner (`watch_ledger.json` with `(size, mtime)` change detection, recursive subfolder scanning, pending copy/settling status, and safe `cleanup_old_outputs`), `yt-dlp` URL/playlist/live-premiere inspector & downloader (with browser cookie support), analytics (including XPSNR & sampled SSIMULACRA2) & merge runners (including `run_conformance_merge` and native trimmed BMX MXF merge with Sony NRT sidecars), built-in FFmpeg `af_whisper` / Whisper CLI + Tesseract PGS/VOBSUB bitmap subtitle OCR runner, `rclone` uploader (with sidecar uploads & FileZilla import), and DCP (BT.1886 → DCI X'Y'Z' 3D LUT)/IMF/Image Sequence packagers.
- `crates/amc-ui` — GPUI desktop interface: dark studio theme, customizable keyboard shortcuts (`Settings -> Shortcuts` with live key recorder & `.amckeys` import/export), drag-and-drop queue cards with outbound OS drag, queue status filter bar (`All` / `Waiting` / `Done` / `Failed`) + one-click `Retry Failed` & `Clear Done`, smart folder drop (hidden/bundle filtering & automatic image-sequence detection), rotating workflow tips, date-tag toggling (`Ctrl/Cmd+D`), encoding groups, preset & options drawer (including AV2 & 7 native waveform visualizer styles with gradients & alpha), clip inspector with picture & sound adjustments + copyable FFmpeg command preview, embedded `libmpv` preview with JKL scrubbing, keyframe timeline markers & lossless `Snap KF` trim, toggleable live stereo dBFS VU meter / 24-band FFT spectrum visualizer, one-click still-frame snapshot (`S`), filmstrip + waveform trim timeline, interactive crop overlay, pop-out Fullscreen Timecode Player window (with volume/mute & display sleep prevention), Audio Track Routing, Metadata Viewer with live search (`Ctrl+F`), Copy Text/JSON, HTML report export & Side-by-Side Comparison + Editor, Merge & Stitching Timeline with Smart Conformance analysis & one-click `Conform & Merge`, Camera Card Import, Screen Capture, Analytics Suite (PSNR / XPSNR / SSIM / VMAF / SSIMULACRA2 + JSON/Markdown/HTML SVG report export), Encode History / Statistics / Last Session Restore / DCP-IMF Tools, Whisper Transcription + PGS/VOBSUB Bitmap Subtitle OCR, `yt-dlp` Downloader with URL/Playlist Inspector, persistent History & Scheduled Downloads, `rclone` Uploader, and Tabbed Settings (including 10 custom FFmpeg slots, FFmpeg capability diagnostics, `avmenc`/`avmdec`/`ssimulacra2_rs` overrides, Preview Cache Cleanup Policy, Comment Date Tags & Settings backup import/export).
- `crates/amc-app` — Desktop executable (`aagedal-media-converter`).
- `crates/amc-mcp` — Local Model Context Protocol (MCP) JSON-RPC stdio server (`aagedal-media-converter-mcp`) exposing 32 media automation tools (including `inspect_native_metadata`, `write_mp4_xmp`, `inspect_mxf`, `inspect_mxf_essence`, `inspect_ivf`, `render_waveform_video`, `analyze_merge_conformance`, `cleanup_preview_cache`, `list_keyframes`, `inspect_url`, `analyze_bitrate`, `analyze_audio_peaks`, `analyze_audio_phase`, `detect_video_events`, `validate_dcp`, `inspect_imf`, `ocr_bitmap_subtitles`, and `capture_screenshot`) sharing `amc-metadata` + `amc-core` + `amc-media`.
- `packaging/` — Linux `.desktop` & AppStream metainfo, Arch `PKGBUILD`, and macOS `.app` bundle assets.

## Prerequisites (Linux)

- Rust toolchain (`rustup`, stable)
- System libraries: `vulkan`, `wayland`, `libxkbcommon`, `fontconfig`, `openssl`, `libmpv`
- Runtime media tools: `ffmpeg`, `ffprobe`, `libmpv` (optional: `yt-dlp`, `whisper-cli` / `whisper.cpp`, `rclone`)

## Build & Run

```bash
# Run full workspace unit + real FFmpeg/libmpv/MCP integration test suite
cargo test --workspace

# Launch the GPUI desktop app (optionally pass files to enqueue immediately)
cargo run -p amc-app -- /path/to/clip.mp4

# Run the local MCP stdio server for AI agent automation
cargo run -p amc-mcp

# Build bundled Linux FFmpeg 9.1 (with Aagedal patches), self-contained libmpv.so.2, and BBC bmxtools 1.6
./packaging/linux/media-build/build.sh
./packaging/linux/media-build/tools/verify.sh

# Assemble self-contained Linux app bundle under dist/
./packaging/linux/bundle-linux.sh
```
