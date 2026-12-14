# Third-Party Licenses & Notices

**Aagedal Media Converter** is Copyright © Truls Aagedal and contributors, licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) for the full license text.

## GPLv3 Corresponding Source & Patches

Self-contained binary distributions (Linux bundles, AppImage, Flatpak, and macOS `.app` bundles) include binaries compiled from GPL/LGPL sources — specifically **FFmpeg 9.1** (built with `--enable-gpl --enable-version3` and zero `--enable-nonfree` components), **libmpv 0.42.0** (built with `-Dgpl=true`), **x264**, and **x265**.

- Full source code, build scripts, pinned upstream versions, and local FFmpeg patches (`movenc-h264-fiel`, `libopenjpegenc-max-size`, `libopenjpegenc-imf`, `af_whisper-canonical-json`, `af_whisper-word-details`) are published in the repository under `packaging/linux/media-build/` and `packaging/macos/`.
- Local FFmpeg filter/codec patches are licensed under **LGPL-2.1-or-later** (see [LICENSES/LGPL-2.1-or-later.txt](LICENSES/LGPL-2.1-or-later.txt) and `packaging/linux/media-build/scripts/ffmpeg/README.md`).
- Complete corresponding source code is available at <https://github.com/aagedal/aagedal-media-converter-rs> (and macOS FFmpeg/MPVKit build scripts at <https://github.com/aagedal/ffmpeg-apple-silicon> and <https://github.com/aagedal/MPVKit>).

---

## 1. Bundled Binaries, Shared Libraries & Models

These components are packaged directly inside self-contained releases (Linux tarball, AppImage, Flatpak, and macOS `.app`):

| Component | Version (Pinned) | License (SPDX) | Upstream | Notes |
| --- | --- | --- | --- | --- |
| **FFmpeg / ffprobe** | 9.1 | `GPL-3.0-or-later` | <https://ffmpeg.org> | FFmpeg is a trademark of Fabrice Bellard. Built with `--enable-gpl --enable-version3` and Aagedal patches. |
| **libmpv** | 0.42.0 / MPVKit-GPL | `GPL-2.0-or-later` (effective `GPL-3.0-or-later` when statically linked with GPLv3 FFmpeg) | <https://mpv.io> | Embedded media preview via runtime FFI (`libmpv.so.2` / `libmpv.2.dylib`). |
| **BBC bmxtools** (`raw2bmx`, `bmxtranswrap`, `mxf2raw`) | 1.6 | `BSD-3-Clause` | <https://github.com/bbc/bmx> | Includes statically linked `libMXF`, `libMXF++` (`BSD-3-Clause`), `uriparser` (`BSD-3-Clause`), and `expat` (`MIT`). |
| **Silero VAD GGML Model** (`ggml-silero-v6.2.0.bin`) | 6.2.0 | `MIT` | <https://github.com/snakers4/silero-vad> | Speech activity gating model for `af_whisper` and `whisper-cli`. |
| **rclone** | 1.76.1 | `MIT` | <https://rclone.org> | Static binary for SFTP, FTP/FTPS, SMB, S3, WebDAV, and rclone remote uploads. |
| **AOM AVM** (`avmenc`, `avmdec`) | research-v15.0.0 | `BSD-3-Clause-Clear` | <https://github.com/AOMediaCodec/avm> | Alliance for Open Media AV2 reference encoder/decoder. |
| **ssimulacra2_rs** | crates.io | `BSD-2-Clause` | <https://github.com/rust-av/ssimulacra2> | Perceptual video/image quality metric CLI. |
| **Tesseract OCR** | 5.5.5 | `Apache-2.0` | <https://github.com/tesseract-ocr/tesseract> | Bitmap subtitle OCR (PGS / VOBSUB). See [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt). |
| **Leptonica** | 1.87.0 | `BSD-2-Clause` | <https://github.com/DanBloomberg/leptonica> | Image processing library statically linked into bundled `tesseract`. |
| **tessdata_fast** (`eng.traineddata`) | main | `Apache-2.0` | <https://github.com/tesseract-ocr/tessdata_fast> | Default English OCR trained model bundled for out-of-the-box subtitle OCR. |

---

## 2. Statically Linked Codec, Filter & Subtitle Libraries (inside bundled FFmpeg & libmpv)

| Library | Version (Linux `media-build`) | License (SPDX) | Upstream |
| --- | --- | --- | --- |
| **x264** | stable | `GPL-2.0-or-later` | <https://www.videolan.org/developers/x264.html> |
| **x265** | 4.2 | `GPL-2.0-or-later` | <https://www.videolan.org/developers/x265.html> |
| **libvpx** | 1.17.0 | `BSD-3-Clause` | <https://chromium.googlesource.com/webm/libvpx> |
| **libaom** | 3.15.3 | `BSD-2-Clause` (+ AOM Patent License 1.0) | <https://aomedia.googlesource.com/aom> |
| **SVT-AV1** | 4.3.0 | `BSD-3-Clause-Clear` | <https://gitlab.com/AOMediaCodec/SVT-AV1> |
| **VVenC** | 1.14.0 | `BSD-3-Clause-Clear` | <https://github.com/fraunhoferhhi/vvenc> |
| **libjxl** (+ Highway, Brotli) | 0.13.0 | `BSD-3-Clause` / `Apache-2.0` / `MIT` | <https://github.com/libjxl/libjxl> |
| **libwebp** | 1.6.0 | `BSD-3-Clause` | <https://chromium.googlesource.com/webm/libwebp> |
| **OpenJPEG** | 2.5.4 | `BSD-2-Clause` | <https://github.com/uclouvain/openjpeg> |
| **Opus** | 1.6.1 | `BSD-3-Clause` | <https://opus-codec.org> |
| **libvorbis** / **libogg** / **libtheora** | 1.3.7 / 1.3.6 / 1.2.0 | `BSD-3-Clause` | <https://xiph.org> |
| **FLAC** | 1.5.0 | `BSD-3-Clause` | <https://xiph.org/flac/> |
| **LAME** | 4.0 | `LGPL-2.0-or-later` | <https://lame.sourceforge.io> |
| **whisper.cpp** | 1.9.5 | `MIT` | <https://github.com/ggml-org/whisper.cpp> |
| **libvmaf** | 3.2.1 | `BSD-2-Clause-Patent` | <https://github.com/Netflix/vmaf> |
| **nv-codec-headers** | n13.1.15.0 | `MIT` | <https://github.com/FFmpeg/nv-codec-headers> |
| **libass** | 0.17.5 | `ISC` | <https://github.com/libass/libass> |
| **FreeType** | 2.15.0 | `FTL` / `GPL-2.0-or-later` | <https://freetype.org> |
| **HarfBuzz** | 15.1.0 | `MIT` | <https://harfbuzz.github.io> |
| **FriBidi** | 1.0.18 | `LGPL-2.1-or-later` | <https://github.com/fribidi/fribidi> |
| **libpng** | 1.6.59 | `libpng-2.0` | <http://www.libpng.org> |
| **libplacebo** | 7.387.0 | `LGPL-2.1-or-later` | <https://code.videolan.org/videolan/libplacebo> |

macOS `libmpv.2.dylib` (assembled from `aagedal/MPVKit`) additionally links statically against OpenSSL (`Apache-2.0`), GnuTLS (`LGPL-2.1-or-later`), GMP (`LGPL-3.0-or-later`), Nettle (`LGPL-3.0-or-later`), libunibreak (`Zlib`), libsmbclient (`GPL-3.0-or-later`), libbluray (`LGPL-2.1-or-later`), libuavs3d (`BSD-3-Clause`), libdovi (`MIT`), MoltenVK (`Apache-2.0`), shaderc (`Apache-2.0`), lcms2 (`MIT`), dav1d (`BSD-2-Clause`), and uchardet (`MPL-1.1`).

---

## 3. Auto-Downloaded Runtime Tools & Optional User-Downloaded Models

These tools are **not** statically embedded in the application binary; they are downloaded on demand into the user's local application data directory (or resolved from system `PATH` if installed by the user):

| Component | License (SPDX) | Upstream | Purpose |
| --- | --- | --- | --- |
| **yt-dlp** | `Unlicense` | <https://github.com/yt-dlp/yt-dlp> | Auto-downloaded web media inspector & downloader. |
| **Deno** | `MIT` | <https://github.com/denoland/deno> | Auto-downloaded JavaScript runtime for `yt-dlp` extraction. |
| **Whisper GGML Models** | `MIT` (OpenAI Whisper) / `Apache-2.0` (NB-Whisper / KB-Whisper) | <https://huggingface.co/ggerganov/whisper.cpp> | User-selected local speech-to-text model weights. |
| **Wav2Vec2 Models** | Model-specific (typically `Apache-2.0` / `MIT`) | Hugging Face Hub | Optional user-supplied CTC forced-alignment weights. |
| **yt-dlp-rs**, **mkvextract**, Linux screen recorders (`gpu-screen-recorder`, `wl-screenrec`, `wf-recorder`) | Respective upstream licenses | Optional system-installed helpers | Invoked as separate processes only when present. |

---

## 4. Core Rust Dependencies

Aagedal Media Converter is built in Rust using permissive open-source crates (MIT / Apache-2.0 / BSD / ISC), including:

- **GPUI** & **gpui-kit** (`Apache-2.0` / `MIT`) — GPU-accelerated desktop UI framework
- **Candle** (`candle-core`, `candle-nn`, `MIT` / `Apache-2.0`) — pure-Rust Wav2Vec2 forced alignment inference
- **image**, **serde**, **serde_json**, **toml**, **thiserror**, **anyhow**, **uuid**, **directories**, **which**, **libloading**, **rfd**, **tracing**, **tempfile**, **smallvec**, **raw-window-handle** (`MIT` / `Apache-2.0`)

---

## 5. Full License Texts Included

Full copies of standard licenses referenced above are distributed alongside this file:

- [LICENSE](LICENSE) — GNU General Public License v3.0 or later (`GPL-3.0-or-later`)
- [LICENSES/GPL-2.0-or-later.txt](LICENSES/GPL-2.0-or-later.txt) — GNU General Public License v2.0 (`GPL-2.0-or-later`)
- [LICENSES/LGPL-2.1-or-later.txt](LICENSES/LGPL-2.1-or-later.txt) — GNU Lesser General Public License v2.1 (`LGPL-2.1-or-later`)
- [LICENSES/Apache-2.0.txt](LICENSES/Apache-2.0.txt) — Apache License 2.0 (`Apache-2.0`)
- [LICENSES/Unlicense.txt](LICENSES/Unlicense.txt) — The Unlicense (`Unlicense`)

### Standard Permissive License Notices (MIT / BSD / ISC)

#### MIT License
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

#### BSD 2-Clause License (Leptonica, ssimulacra2_rs, OpenJPEG, libaom, dav1d)
> Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:
> 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

#### BSD 3-Clause & BSD 3-Clause Clear License (BBC bmxtools, AOM AVM, SVT-AV1, VVenC, libvpx, libjxl, libwebp, Opus, Xiph/FLAC)
> Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:
> 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.
> 3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products derived from this software without specific prior written permission.
>
> (For `BSD-3-Clause-Clear` components such as AOM AVM, SVT-AV1, and VVenC: NO EXPRESS OR IMPLIED LICENSES TO ANY PARTY'S PATENT RIGHTS ARE GRANTED BY THIS LICENSE.)
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
