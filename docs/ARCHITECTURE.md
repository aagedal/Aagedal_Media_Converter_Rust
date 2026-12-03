# Aagedal Media Converter 5.0 — Rust + GPUI Architecture

This repository is the pure-Rust, cross-platform (Linux + macOS first) rewrite of
[Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter) using
**GPUI** + **`gpui-kit` (`gpui-component`)**, **FFmpeg / ffprobe**, and **libmpv**.

## Workspace Crates

| Crate | Purpose | UI / OS Coupling |
| --- | --- | --- |
| `crates/amc-core` | Pure domain models: export presets, FFmpeg command builder, queue state machine, metadata types, `-progress pipe:1` parser, timecode/ETA formatting, persistent settings | None (100% portable, fast unit tests) |
| `crates/amc-media` | Process orchestration & media engine: cross-platform binary resolver, `ffprobe` JSON metadata prober, FFmpeg converter with live progress + clean cancellation, thumbnail extractor, dynamic `libmpv` FFI player | Subprocess + runtime `libmpv` FFI |
| `crates/amc-ui` | GPUI desktop interface built on `gpui-kit` (`gpui-component`): dark studio theme, queue list & cards, preset selector, output folder bar, inspector, embedded `libmpv` preview spike | GPUI / `gpui-kit` |
| `crates/amc-app` | Desktop binary entry point (`aagedal-media-converter`), CLI file enqueueing, logging, window bootstrap | Thin host binary |
| `crates/amc-mcp` *(planned M4)* | Local MCP server sharing `amc-core` + `amc-media` | Headless |

## Porting Roadmap (M0 → M5)

- **M0 — Foundation & Spike** *(done)*: Cargo workspace, native Wayland/Vulkan + Metal GPUI shell, dynamic `libmpv` frame rendering spike inside GPUI.
- **M1 — Core Converter MVP** *(done)*: Queue management, native file picker + drag-and-drop, `ffprobe` metadata inspection, thumbnails, core built-in FFmpeg presets (VideoLoop, H.264, H.265, AV1, VP9, ProRes, DNxHR, CineForm, FFV1, TV HEVC, AVC-Intra, XDCAM HD422, Proxy, Stream Copy, Audio Only, Animated Still), batch conversion with live progress/speed/ETA/cancel, output folder & suffix/template naming.
- **M2 — Preview, Trim, Crop & Fullscreen Player** *(mostly done)*: Embedded `libmpv` JKL scrubbing, in/out trim timeline with filmstrip, interactive crop overlay, audio track routing, fullscreen timecode player (with zero-copy GPU surface / DMA-BUF / IOSurface upgrade path).
- **M3 — Pro Workflows** *(done)*: Metadata viewer/comparison + C2PA, merge & stitching timeline (stream copy + normalized re-encode with crossfades), watch folders, EBU R128 loudness normalization (single & 2-pass), analytics (LUFS/True Peak/LRA, silence detection + auto-trim, PSNR/SSIM/VMAF), custom FFmpeg slots, tabbed Settings view.
- **M4 — Ecosystem & Extended Tooling** *(in progress)*: `yt-dlp` downloader *(done)*, Whisper/NeMo transcription, `rclone` upload, DCP/IMF/AV2/image sequences, local MCP server.
- **M5 — Multi-Platform Static FFmpeg & Packaging**: Fork/extend `aagedal/ffmpeg-apple-silicon` with Linux `x86_64`/`arm64` static builds (VA-API, NVENC, QSV, Vulkan Video), AUR / AppImage / Flatpak + macOS `.app` bundle.

## Hardware Acceleration Mapping

| macOS (Swift v4) | Rust v5 (macOS) | Rust v5 (Linux) | Fallback (All) |
| --- | --- | --- | --- |
| `h264_videotoolbox` | `h264_videotoolbox` | `h264_vaapi` / `h264_nvenc` (when selected) | `libx264` |
| `hevc_videotoolbox` | `hevc_videotoolbox` | `hevc_vaapi` / `hevc_nvenc` (when selected) | `libx265` |
| `prores_videotoolbox` | `prores_videotoolbox` | `prores_ks` | `prores_ks` |
| AVFoundation preview | `libmpv` | `libmpv` | `libmpv` |
