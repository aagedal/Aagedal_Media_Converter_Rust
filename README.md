<img src="assets/icon.svg" width="64" height="64" alt="">

# Aagedal Media Converter 5.0 (Rust + GPUI)

Cross-platform Rust + [GPUI](https://www.gpui.rs/) (`gpui-kit`) rewrite of [Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter), targeting **Linux (Wayland/Vulkan)** and **macOS (Metal)**.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate layout and completed M0–M5 roadmap.

## Workspace Structure

- `crates/amc-core` — Pure domain models: 21 built-in + 5 custom export presets, FFmpeg command builder, `-progress` parser, queue state machine, trim/crop/audio routing, EBU R128 loudness normalization, analytics parsers (LUFS/silence/PSNR/SSIM/VMAF), merge/crossfade plans, metadata/timecode editor, subtitles, Whisper SRT/VTT/TXT, rclone config, Image Sequences, SMPTE DCP & IMF XML manifests (RFC 3174 SHA-1), filename templates, TOML settings.
- `crates/amc-media` — Subprocess orchestration & media engine: binary discovery (`ffmpeg`, `ffprobe`, `raw2bmx`, `bmxtranswrap`, `mxf2raw`, `mpv`, `yt-dlp`, `whisper-cli`, `rclone`), `ffprobe` + `mxf2raw` + C2PA prober, PNG thumbnail/filmstrip/waveform extractors, FFmpeg batch runner with 2-pass loudness + `bmxtranswrap` broadcast MXF rewrapping + cancellation, dynamic `libmpv` FFI player (`MPV_RENDER_API_TYPE_SW`), watch folder scanner, `yt-dlp` downloader, analytics & merge runners, built-in FFmpeg `af_whisper` / Whisper CLI runner, `rclone` uploader, and DCP/IMF/Image Sequence packagers.
- `crates/amc-ui` — GPUI desktop interface: dark studio theme, drag-and-drop queue cards, preset & options drawer, embedded `libmpv` preview with JKL scrubbing, filmstrip + waveform trim timeline, interactive crop overlay, pop-out Fullscreen Timecode Player window, Audio Track Routing, Metadata Viewer & Side-by-Side Comparison + Editor, Merge & Stitching Timeline, Analytics Suite, Whisper Transcription, `yt-dlp` Downloader, `rclone` Uploader, and Tabbed Settings.
- `crates/amc-app` — Desktop executable (`aagedal-media-converter`).
- `crates/amc-mcp` — Local Model Context Protocol (MCP) JSON-RPC stdio server (`aagedal-media-converter-mcp`) exposing 12 media automation tools (including `inspect_mxf`) sharing `amc-core` + `amc-media`.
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
