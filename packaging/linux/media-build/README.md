# Linux FFmpeg + libmpv + bmxtools Build System

Modular static-codec build system for bundling **FFmpeg 9.1** (`ffmpeg`, `ffprobe`), self-contained **libmpv 0.42.0** (`libmpv.so.2`), and **BBC bmxtools 1.6** (`raw2bmx`, `bmxtranswrap`, `mxf2raw`) with Aagedal Media Converter on Linux (`x86_64` and `aarch64`).

Adapted directly from [aagedal/ffmpeg-apple-silicon](https://github.com/aagedal/ffmpeg-apple-silicon), keeping identical pinned codec versions and Aagedal FFmpeg patches (`movenc-h264-fiel`, `libopenjpegenc-max-size`, `libopenjpegenc-imf`, `af_whisper-canonical-json`, `af_whisper-word-details`), while extending it for Linux hardware acceleration (NVENC/NVDEC via `ffnvcodec` + VA-API) and building `libmpv.so.2` statically linked against the same FFmpeg 9.1, `libplacebo`, and `libass`.

## Quick Start

```bash
cd packaging/linux/media-build
./build.sh           # Build (or resume) FFmpeg + ffprobe + libmpv.so.2
./tools/verify.sh    # Verify codecs, filters, symbols, and ldd dependencies
```

Options:
- `./build.sh --clean` — clean rebuild from scratch
- `./build.sh --resume` — continue from the last completed component (default)
- `./build.sh --ffmpeg-only` — build only the codec stack + `ffmpeg` / `ffprobe`
- `./build.sh --mpv-only` — build only `libplacebo` + `libmpv.so.2` (after FFmpeg)
- `./build.sh --bmx-only` — build only BBC `bmxtools` (`raw2bmx`, `bmxtranswrap`, `mxf2raw`)

## Output Layout

Artifacts are written to `dist/<arch>/`:

```text
dist/x86_64/
├── bin/
│   ├── ffmpeg
│   ├── ffprobe
│   ├── raw2bmx
│   ├── bmxtranswrap
│   └── mxf2raw
├── lib/
│   ├── libmpv.so -> libmpv.so.2
│   └── libmpv.so.2
└── README.md
```

## Bundling with the App

Run `packaging/linux/bundle-linux.sh` from the repository root to build the Rust workspace in release mode and package the app together with `bin/ffmpeg`, `bin/ffprobe`, `bin/raw2bmx`, `bin/bmxtranswrap`, `bin/mxf2raw`, and `lib/libmpv.so.2`.

## License

Built with `--enable-gpl --enable-version3` and zero nonfree components (GPLv3+).
