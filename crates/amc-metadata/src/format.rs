use serde::{Deserialize, Serialize};
use std::path::Path;

/// Top-level media format classification (ported from SwiftMediaMetadata `FormatDetector`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaFormat {
    Video(VideoFormat),
    Audio(AudioFormat),
    Image(ImageFormat),
    C2paSidecar,
    XmpSidecar,
}

impl MediaFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Video(v) => v.display_name(),
            Self::Audio(a) => a.display_name(),
            Self::Image(i) => i.display_name(),
            Self::C2paSidecar => "C2PA Sidecar",
            Self::XmpSidecar => "XMP Sidecar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoFormat {
    Mp4,
    Mov,
    M4v,
    Braw,
    RedRaw,
    NikonRaw,
    CanonCrm,
    CanonCrl,
    Mxf,
    SonyXocn,
    ArriRaw,
    Matroska,
    Webm,
    Avi,
    MpegTs,
    M2ts,
    MpegPs,
    Ivf,
}

impl VideoFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Mp4 => "MPEG-4 (MP4)",
            Self::Mov => "QuickTime (MOV)",
            Self::M4v => "MPEG-4 Video (M4V)",
            Self::Braw => "Blackmagic RAW (BRAW)",
            Self::RedRaw => "RED RAW (R3D)",
            Self::NikonRaw => "Nikon N-RAW",
            Self::CanonCrm => "Canon Cinema RAW Light (CRM)",
            Self::CanonCrl => "Canon Cinema RAW Light Proxy (CRL)",
            Self::Mxf => "MXF (SMPTE 377)",
            Self::SonyXocn => "Sony X-OCN (MXF)",
            Self::ArriRaw => "ARRIRAW (MXF)",
            Self::Matroska => "Matroska (MKV)",
            Self::Webm => "WebM",
            Self::Avi => "AVI (RIFF)",
            Self::MpegTs => "MPEG Transport Stream",
            Self::M2ts => "Blu-ray M2TS",
            Self::MpegPs => "MPEG Program Stream",
            Self::Ivf => "IVF",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioFormat {
    Wav,
    Aiff,
    Flac,
    Mp3,
    M4a,
    OggVorbis,
    OggOpus,
}

impl AudioFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Wav => "WAVE / Broadcast WAVE",
            Self::Aiff => "AIFF",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
            Self::M4a => "MPEG-4 Audio (M4A)",
            Self::OggVorbis => "Ogg Vorbis",
            Self::OggOpus => "Ogg Opus",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Tiff,
    Dng,
    Cr3,
    Heif,
    Avif,
    Webp,
    JpegXl,
    Gif,
    Psd,
    Pdf,
    Bmp,
    Svg,
    Raw,
}

impl ImageFormat {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Tiff => "TIFF",
            Self::Dng => "Adobe DNG",
            Self::Cr3 => "Canon CR3",
            Self::Heif => "HEIF / HEIC",
            Self::Avif => "AVIF",
            Self::Webp => "WebP",
            Self::JpegXl => "JPEG XL",
            Self::Gif => "GIF",
            Self::Psd => "Adobe Photoshop (PSD)",
            Self::Pdf => "PDF",
            Self::Bmp => "BMP",
            Self::Svg => "SVG",
            Self::Raw => "Camera RAW",
        }
    }
}

/// Detects media format from file header magic bytes, with optional path extension disambiguation.
pub fn detect_format(header: &[u8], path: Option<&Path>) -> Option<MediaFormat> {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    if header.len() >= 12 {
        // JPEG: FF D8 FF
        if header[0] == 0xFF && header[1] == 0xD8 && header[2] == 0xFF {
            return Some(MediaFormat::Image(ImageFormat::Jpeg));
        }

        // PNG: 89 50 4E 47 0D 0A 1A 0A
        if header.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(MediaFormat::Image(ImageFormat::Png));
        }

        // JPEG XL container or codestream
        if header.starts_with(&[0x00, 0x00, 0x00, 0x0C, 0x4A, 0x58, 0x4C, 0x20])
            || (header[0] == 0xFF && header[1] == 0x0A)
        {
            return Some(MediaFormat::Image(ImageFormat::JpegXl));
        }

        // RIFF / RF64 containers (WebP, AVI, WAV / Broadcast WAVE)
        if &header[0..4] == b"RIFF" {
            return match &header[8..12] {
                b"WEBP" => Some(MediaFormat::Image(ImageFormat::Webp)),
                b"AVI " => Some(MediaFormat::Video(VideoFormat::Avi)),
                b"WAVE" => Some(MediaFormat::Audio(AudioFormat::Wav)),
                _ => None,
            };
        }
        if &header[0..4] == b"RF64" && &header[8..12] == b"WAVE" {
            return Some(MediaFormat::Audio(AudioFormat::Wav));
        }

        // AIFF / AIFC
        if &header[0..4] == b"FORM" && (&header[8..12] == b"AIFF" || &header[8..12] == b"AIFC") {
            return Some(MediaFormat::Audio(AudioFormat::Aiff));
        }

        // FLAC
        if &header[0..4] == b"fLaC" {
            return Some(MediaFormat::Audio(AudioFormat::Flac));
        }

        // Ogg (Opus / Vorbis)
        if &header[0..4] == b"OggS" {
            if header.windows(8).any(|w| w == b"OpusHead") {
                return Some(MediaFormat::Audio(AudioFormat::OggOpus));
            }
            return Some(MediaFormat::Audio(AudioFormat::OggVorbis));
        }

        // EBML / Matroska / WebM: 1A 45 DF A3
        if header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            if header.windows(4).any(|w| w == b"webm") || ext.as_deref() == Some("webm") {
                return Some(MediaFormat::Video(VideoFormat::Webm));
            }
            return Some(MediaFormat::Video(VideoFormat::Matroska));
        }

        // MXF SMPTE 377 partition pack KLV key (allowing SMPTE run-in bytes before the UL)
        const MXF_PARTITION_PREFIX: [u8; 12] = [
            0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01,
        ];
        if header.starts_with(&MXF_PARTITION_PREFIX)
            || header
                .windows(MXF_PARTITION_PREFIX.len())
                .any(|w| w == MXF_PARTITION_PREFIX)
        {
            return Some(MediaFormat::Video(VideoFormat::Mxf));
        }

        // RED RAW (R3D): length + "RED1" or "RED2" at offset 4
        if &header[4..8] == b"RED1" || &header[4..8] == b"RED2" {
            return Some(MediaFormat::Video(VideoFormat::RedRaw));
        }

        // IVF: "DKIF"
        if &header[0..4] == b"DKIF" {
            return Some(MediaFormat::Video(VideoFormat::Ivf));
        }

        // JUMBF / C2PA sidecar: box type "jumb" at offset 4
        if &header[4..8] == b"jumb" {
            return Some(MediaFormat::C2paSidecar);
        }

        // ISO-BMFF (`ftyp` at offset 4) or QuickTime (`wide`/`mdat`/`moov`/`free`/`skip`/`pnot`)
        if &header[4..8] == b"ftyp" {
            let major = &header[8..12];
            if major == b"avif" || major == b"avis" {
                return Some(MediaFormat::Image(ImageFormat::Avif));
            }
            if matches!(major, b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1") {
                return Some(MediaFormat::Image(ImageFormat::Heif));
            }
            if major == b"crx " {
                if ext.as_deref() == Some("crm") {
                    return Some(MediaFormat::Video(VideoFormat::CanonCrm));
                }
                if ext.as_deref() == Some("crl") {
                    return Some(MediaFormat::Video(VideoFormat::CanonCrl));
                }
                return Some(MediaFormat::Image(ImageFormat::Cr3));
            }
            if major == b"niko" {
                return Some(MediaFormat::Video(VideoFormat::NikonRaw));
            }
            if major == b"qt  " {
                if ext.as_deref() == Some("braw") {
                    return Some(MediaFormat::Video(VideoFormat::Braw));
                }
                return Some(MediaFormat::Video(VideoFormat::Mov));
            }
            if major == b"M4A " {
                return Some(MediaFormat::Audio(AudioFormat::M4a));
            }
            if major == b"M4V " {
                return Some(MediaFormat::Video(VideoFormat::M4v));
            }
            if ext.as_deref() == Some("braw") {
                return Some(MediaFormat::Video(VideoFormat::Braw));
            }
            if ext.as_deref() == Some("mov") {
                return Some(MediaFormat::Video(VideoFormat::Mov));
            }
            return Some(MediaFormat::Video(VideoFormat::Mp4));
        }

        // Classic QuickTime / Blackmagic RAW without `ftyp` (starts with `wide`, `mdat`, `moov`, `free`, `skip`)
        if matches!(&header[4..8], b"wide" | b"mdat" | b"moov" | b"free" | b"skip") {
            if ext.as_deref() == Some("braw") {
                return Some(MediaFormat::Video(VideoFormat::Braw));
            }
            return Some(MediaFormat::Video(VideoFormat::Mov));
        }

        // PSD: "8BPS"
        if &header[0..4] == b"8BPS" {
            return Some(MediaFormat::Image(ImageFormat::Psd));
        }

        // PDF: "%PDF-"
        if header.starts_with(b"%PDF-") {
            return Some(MediaFormat::Image(ImageFormat::Pdf));
        }

        // GIF87a / GIF89a
        if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
            return Some(MediaFormat::Image(ImageFormat::Gif));
        }

        // TIFF / DNG / RAW (II 42 00 or MM 00 42, or BigTIFF 43)
        let is_tiff_le = header[0] == b'I'
            && header[1] == b'I'
            && matches!(u16::from_le_bytes([header[2], header[3]]), 42 | 43 | 0x0055);
        let is_tiff_be = header[0] == b'M'
            && header[1] == b'M'
            && matches!(u16::from_be_bytes([header[2], header[3]]), 42 | 43);
        if is_tiff_le || is_tiff_be {
            return match ext.as_deref() {
                Some("dng") => Some(MediaFormat::Image(ImageFormat::Dng)),
                Some("cr2" | "nef" | "arw" | "rw2" | "orf" | "pef" | "srw") => {
                    Some(MediaFormat::Image(ImageFormat::Raw))
                }
                _ => Some(MediaFormat::Image(ImageFormat::Tiff)),
            };
        }

        // MP3 (ID3 tag or MPEG sync frame)
        if &header[0..3] == b"ID3"
            || (header[0] == 0xFF && (header[1] & 0xE0) == 0xE0 && ext.as_deref() == Some("mp3"))
        {
            return Some(MediaFormat::Audio(AudioFormat::Mp3));
        }

        // MPEG-TS (0x47 sync every 188 bytes) or M2TS (0x47 at byte 4, every 192 bytes)
        if header.len() >= 189 && header[0] == 0x47 && header[188] == 0x47 {
            return Some(MediaFormat::Video(VideoFormat::MpegTs));
        }
        if header.len() >= 197 && header[4] == 0x47 && header[196] == 0x47 {
            return Some(MediaFormat::Video(VideoFormat::M2ts));
        }

        // MPEG-PS pack start code: 00 00 01 BA
        if header.starts_with(&[0x00, 0x00, 0x01, 0xBA]) {
            return Some(MediaFormat::Video(VideoFormat::MpegPs));
        }

        // BMP
        if &header[0..2] == b"BM" {
            return Some(MediaFormat::Image(ImageFormat::Bmp));
        }
    }

    // Text-based XML formats (XMP sidecar / SVG); use lossy decoding so a multibyte
    // UTF-8 sequence straddling byte 512 never hides the XML root element.
    let head = &header[..header.len().min(512)];
    let txt_cow = String::from_utf8_lossy(head);
    let txt = txt_cow.trim_start();
    if txt.contains("<x:xmpmeta") || txt.contains("<rdf:RDF") {
        return Some(MediaFormat::XmpSidecar);
    }
    if txt.contains("<svg") {
        return Some(MediaFormat::Image(ImageFormat::Svg));
    }

    // Fallback to extension when header is ambiguous
    match ext.as_deref()? {
        "mp4" => Some(MediaFormat::Video(VideoFormat::Mp4)),
        "mov" => Some(MediaFormat::Video(VideoFormat::Mov)),
        "m4v" => Some(MediaFormat::Video(VideoFormat::M4v)),
        "mkv" => Some(MediaFormat::Video(VideoFormat::Matroska)),
        "webm" => Some(MediaFormat::Video(VideoFormat::Webm)),
        "mxf" => Some(MediaFormat::Video(VideoFormat::Mxf)),
        "braw" => Some(MediaFormat::Video(VideoFormat::Braw)),
        "r3d" => Some(MediaFormat::Video(VideoFormat::RedRaw)),
        "crm" => Some(MediaFormat::Video(VideoFormat::CanonCrm)),
        "svg" => Some(MediaFormat::Image(ImageFormat::Svg)),
        "c2pa" => Some(MediaFormat::C2paSidecar),
        "xmp" => Some(MediaFormat::XmpSidecar),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_video_image_and_audio_magic() {
        assert_eq!(
            detect_format(b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00", None),
            Some(MediaFormat::Video(VideoFormat::Mp4))
        );
        assert_eq!(
            detect_format(b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00", None),
            Some(MediaFormat::Video(VideoFormat::Mov))
        );
        assert_eq!(
            detect_format(b"\x00\x00\x00\x14ftypniko\x00\x00\x00\x00", None),
            Some(MediaFormat::Video(VideoFormat::NikonRaw))
        );
        assert_eq!(
            detect_format(
                &[0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 0x01, 0x00, 0x00, 0x00],
                Some(Path::new("clip.mkv"))
            ),
            Some(MediaFormat::Video(VideoFormat::Matroska))
        );
        assert_eq!(
            detect_format(
                &[0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01, 0x02],
                None
            ),
            Some(MediaFormat::Video(VideoFormat::Mxf))
        );
        assert_eq!(
            detect_format(b"\x89PNG\r\n\x1a\n\x00\x00\x00\r", None),
            Some(MediaFormat::Image(ImageFormat::Png))
        );
        // Multibyte UTF-8 character straddling byte 512 in an SVG header
        let mut svg = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"><!-- ".to_vec();
        svg.resize(511, b'a');
        svg.extend_from_slice("é-->".as_bytes());
        assert_eq!(
            detect_format(&svg, None),
            Some(MediaFormat::Image(ImageFormat::Svg))
        );
        // Extension fallback for `.svg` when header doesn't contain `<svg` within 512 bytes
        assert_eq!(
            detect_format(b"<?xml version=\"1.0\"?>", Some(Path::new("logo.svg"))),
            Some(MediaFormat::Image(ImageFormat::Svg))
        );
    }
}
