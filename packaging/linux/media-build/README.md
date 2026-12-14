# Linux Self-Contained Media & Tooling Build System

Modular static build system for bundling every binary required for full out-of-the-box functionality of Aagedal Media Converter on Linux (`x86_64` and `aarch64`) — suitable for portable tarballs, **AppImage**, and **Flatpak**.

Matches the SwiftUI macOS version's bundled toolset:
- **FFmpeg 9.1** (`ffmpeg`, `ffprobe`) — static codec stack + Aagedal patches (`movenc-h264-fiel`, `libopenjpegenc-max-size`, `libopenjpegenc-imf`, `af_whisper-canonical-json`, `af_whisper-word-details`) + NVENC/NVDEC & VA-API
- **libmpv 0.42.0** (`libmpv.so.2`) — statically linked against the same FFmpeg 9.1, `libplacebo`, and `libass`
- **BBC bmxtools 1.6** (`raw2bmx`, `bmxtranswrap`, `mxf2raw`) — broadcast MXF / RDD 9 / AS-11 / OP-Atom / DCP & IMF audio
- **Silero VAD** (`models/ggml-silero-v6.2.0.bin`) — speech gating for FFmpeg `af_whisper`
- **rclone** — static binary for SFTP/FTP/FTPS/SMB/S3/WebDAV delivery
- **AOM AVM** (`avmenc`, `avmdec`) — experimental AV2 reference encoder/decoder
- **ssimulacra2_rs** — perceptual video quality analytics metric
- **Tesseract OCR + Leptonica** (`tesseract` + `tessdata/eng.traineddata`) — PGS/VOBSUB bitmap subtitle OCR

> **Auto-downloaded at runtime:** `yt-dlp` and `deno` are automatically downloaded (and updatable in-app) into the user-writable data directory (`~/.local/share/AagedalMediaConverter/bin`), so they work seamlessly even inside read-only AppImage or Flatpak packages.

## Quick Start

```bash
cd packaging/linux/media-build
./build.sh           # Build (or resume) the full self-contained media & helper bundle
./tools/verify.sh    # Verify codecs, filters, symbols, tessdata, and ELF portability
```

Options:
- `./build.sh --clean` — clean rebuild from scratch
- `./build.sh --resume` — continue from the last completed component (default)
- `./build.sh --core-only` — build only FFmpeg/ffprobe, libmpv, bmxtools, and Silero VAD
- `./build.sh --ffmpeg-only` / `--mpv-only` / `--bmx-only` / `--vad-only`
- `./build.sh --rclone-only` / `--avm-only` / `--ssimulacra2-only` / `--tesseract-only`

## Output Layout

Artifacts are written to `dist/<arch>/`:

```text
dist/x86_64/
├── bin/
│   ├── ffmpeg
│   ├── ffprobe
│   ├── raw2bmx
│   ├── bmxtranswrap
│   ├── mxf2raw
│   ├── rclone
│   ├── avmenc
│   ├── avmdec
│   ├── ssimulacra2_rs
│   └── tesseract
├── lib/
│   ├── libmpv.so -> libmpv.so.2
│   └── libmpv.so.2
├── models/
│   └── ggml-silero-v6.2.0.bin
├── tessdata/
│   └── eng.traineddata
└── README.md
```

## Packaging

- **Portable Linux directory:** `./packaging/linux/bundle-linux.sh`
- **AppImage:** `./packaging/linux/build-appimage.sh`
- **Flatpak:** see `packaging/linux/flatpak/com.aagedal.MediaConverter.yml`

## License

Built with `--enable-gpl --enable-version3` and zero nonfree components (GPLv3+).
