# Aagedal Media Converter 5.0 — Rust + GPUI Architecture

This repository is the pure-Rust, cross-platform (Linux + macOS) rewrite of
[Aagedal Media Converter](https://github.com/aagedal/Aagedal-Media-Converter) using
**GPUI** + **`gpui-kit`**, **FFmpeg / ffprobe**, and **libmpv**.

## Workspace Crates

| Crate | Purpose | UI / OS Coupling |
| --- | --- | --- |
| `crates/amc-metadata` | Pure-Rust media metadata engine (port of `SwiftMediaMetadata`): magic format detection, JUMBF/CBOR/COSE C2PA Content Credentials, Sony NonRealTimeMeta (RDD-18) camera & ASC CDL, EXIF/TIFF IFDs, XMP packet reader/writer, stream-safe ISO-BMFF (MP4/MOV) reader & lossless XMP writer, EBML Matroska/WebM reader | None (zero subprocesses, pure Rust) |
| `crates/amc-core` | Pure domain models: 21 built-in + 5 custom export presets, FFmpeg command builder, queue state machine, trim/crop/audio routing, EBU R128 loudness, analytics parsers, merge/stitching plans, metadata/timecode editor, subtitles, Whisper SRT/VTT/TXT, rclone config, Image Sequences, SMPTE DCP/IMF XML manifests, filename templates, TOML settings | None (100% portable, fast unit tests) |
| `crates/amc-media` | Process orchestration & media engine: cross-platform binary resolver, `ffprobe` + C2PA prober, FFmpeg converter with live progress + clean cancellation, thumbnail/filmstrip/waveform extractors, dynamic `libmpv` FFI player, watch folder scanner, `yt-dlp` downloader, analytics (LUFS/silence/PSNR/SSIM/VMAF), merge/crossfade runner, Whisper runner, `rclone` uploader, DCP/IMF/Image Sequence packagers | Subprocess + runtime `libmpv` FFI |
| `crates/amc-ui` | GPUI desktop interface built on `gpui-kit`: dark studio theme, queue list & cards, preset & options drawer, clip inspector, embedded `libmpv` preview + filmstrip/waveform timeline + crop overlay, Fullscreen Timecode Player window, Metadata Viewer/Comparison, Merge Timeline, Analytics Suite, Transcription, Cloud Upload, Web Downloader, Tabbed Settings | GPUI / `gpui-kit` |
| `crates/amc-app` | Desktop binary entry point (`aagedal-media-converter`), CLI file enqueueing, logging, window bootstrap | Thin host binary |
| `crates/amc-mcp` | Local Model Context Protocol (MCP) JSON-RPC 2.0 stdio server (`aagedal-media-converter-mcp`) sharing `amc-core` + `amc-media` | Headless stdio |

## Porting Roadmap (M0 → M5)

- **M0 — Foundation & Spike** *(done)*: Cargo workspace, native Wayland/Vulkan + Metal GPUI shell, dynamic `libmpv` frame rendering inside GPUI.
- **M1 — Core Converter MVP** *(done)*: Queue management, native file picker + drag-and-drop, `ffprobe` metadata inspection, thumbnails, core built-in FFmpeg presets (VideoLoop, VideoLoopWithSound, H.264, H.265, AV1, VP9, ProRes, DNxHR, CineForm, FFV1, TV HEVC, AVC-Intra, XDCAM HD422, Proxy, Stream Copy, Audio Only, Animated Still, Waveform Video, Image Sequence, DCP, IMF), batch conversion with live progress/speed/ETA/cancel, output folder & suffix/template naming.
- **M2 — Preview, Trim, Crop & Fullscreen Player** *(done)*: Embedded `libmpv` JKL scrubbing, in/out trim timeline with filmstrip & audio waveform overlay, interactive crop overlay, audio track routing, pop-out Fullscreen Timecode Player window with SMPTE HUD and bidirectional trim sync.
- **M3 — Pro Workflows** *(done)*: Metadata viewer/editor/comparison + C2PA + SMPTE timecode override + fast lossless metadata remux, subtitle soft-mux & hard burn-in, merge & stitching timeline (stream copy + normalized re-encode with crossfades), watch folders, EBU R128 loudness normalization (single & 2-pass), analytics (LUFS/True Peak/LRA, silence detection + auto-trim, PSNR/SSIM/VMAF), custom FFmpeg slots, tabbed Settings view.
- **M4 — Ecosystem & Extended Tooling** *(done)*: `yt-dlp` downloader, local Whisper speech-to-text transcription (SRT/VTT/TXT + subtitle attach), `rclone` cloud upload + post-conversion auto-upload, Image Sequence import/export, SMPTE DCP (J2K XYZ) & IMF (App 2E / RDD 45) packages, and local MCP server (`crates/amc-mcp`).
- **M5 — Cross-Platform Packaging** *(done)*: Linux `.desktop` entry, AppStream metainfo, Arch Linux `PKGBUILD`, and macOS `Info.plist` + `.app` bundle script under `packaging/`.

## Hardware Acceleration Mapping

| macOS (Swift v4) | Rust v5 (macOS) | Rust v5 (Linux) | Fallback (All) |
| --- | --- | --- | --- |
| `h264_videotoolbox` | `h264_videotoolbox` | `h264_vaapi` / `h264_nvenc` (when selected) | `libx264` |
| `hevc_videotoolbox` | `hevc_videotoolbox` | `hevc_vaapi` / `hevc_nvenc` (when selected) | `libx265` |
| `prores_videotoolbox` | `prores_videotoolbox` | `prores_ks` | `prores_ks` |
| AVFoundation preview | `libmpv` | `libmpv` | `libmpv` |
