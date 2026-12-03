<img src="assets/icon.svg" width="64" height="64" alt="">

# Aagedal Media Converter 5.0 (Rust + GPUI)

Cross-platform Rust + [GPUI](https://www.gpui.rs/) (`gpui-kit` / `gpui-component`) rewrite of [Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter), targeting **Linux (Wayland/Vulkan)** and **macOS (Metal)** first.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate layout and M0–M5 porting roadmap.

## Workspace Structure

- `crates/amc-core` — Pure domain models, 17 built-in export presets, FFmpeg command builder, `-progress` parser, queue state machine, TOML settings.
- `crates/amc-media` — Binary discovery, `ffprobe` metadata inspection, PNG thumbnail extraction, FFmpeg batch runner with live progress + cancellation, and a dynamic `libmpv` FFI player (`MPV_RENDER_API_TYPE_SW` → GPUI `RenderImage`).
- `crates/amc-ui` — GPUI desktop UI (dark studio theme, drag-and-drop queue cards, preset selector drawer, clip inspector, embedded `libmpv` preview panel).
- `crates/amc-app` — Desktop executable (`aagedal-media-converter`).

## Prerequisites (Linux)

- Rust toolchain (`rustup`, stable)
- System libraries: `vulkan`, `wayland`, `libxkbcommon`, `fontconfig`, `openssl`, `libmpv`
- Runtime media tools: `ffmpeg`, `ffprobe` (and `mpv` / `libmpv` for embedded preview)

## Build & Run

```bash
# Run core + media integration tests (generates real test clip, probes, converts, and decodes via libmpv)
cargo test -p amc-core -p amc-media

# Launch the GPUI desktop app (optionally pass files to enqueue immediately)
cargo run -p amc-app -- /path/to/clip.mp4
```
