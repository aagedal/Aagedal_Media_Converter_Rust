# Building the Flatpak Package

This Flatpak bundles the entire self-contained Aagedal Media Converter stack into `/app`:

- `/app/bin/aagedal-media-converter` & `/app/bin/aagedal-media-converter-mcp`
- `/app/bin/ffmpeg` & `/app/bin/ffprobe` (FFmpeg 9.1 + Aagedal patches + `af_whisper` + `libvmaf` + `libopenjpeg`)
- `/app/bin/raw2bmx`, `/app/bin/bmxtranswrap`, `/app/bin/mxf2raw` (BBC bmxtools)
- `/app/bin/rclone`, `/app/bin/avmenc`, `/app/bin/avmdec`, `/app/bin/ssimulacra2_rs`, `/app/bin/tesseract`
- `/app/lib/libmpv.so.2`
- `/app/share/aagedal-media-converter/models/ggml-silero-v6.2.0.bin`
- `/app/share/aagedal-media-converter/tessdata/eng.traineddata`
- `/app/share/licenses/com.aagedal.MediaConverter/` (`LICENSE`, `THIRD_PARTY_LICENSES.md`, and full SPDX texts)

`yt-dlp` and `deno` are automatically downloaded (and updatable in-app) into the writable Flatpak app data directory (`$XDG_DATA_HOME/AagedalMediaConverter/bin`), and Whisper GGML weights download into `$XDG_DATA_HOME/AagedalMediaConverter/whisper-models`.

## Build Steps

```bash
# 1. Build the static Linux media & helper toolchain
./packaging/linux/media-build/build.sh
./packaging/linux/media-build/tools/verify.sh

# 2. Assemble the Linux release bundle under dist/
./packaging/linux/bundle-linux.sh

# 3. Build & install the Flatpak locally (or export a .flatpak bundle)
flatpak-builder --force-clean --user --install \
    build-flatpak packaging/linux/flatpak/com.aagedal.MediaConverter.yml

# Optional: create a single distributable .flatpak file
flatpak-builder --force-clean --repo=flatpak-repo \
    build-flatpak packaging/linux/flatpak/com.aagedal.MediaConverter.yml
flatpak build-bundle flatpak-repo \
    dist/com.aagedal.MediaConverter.flatpak com.aagedal.MediaConverter
```
