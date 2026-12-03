use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImageSequenceFormat {
    #[default]
    Png,
    Jpeg,
    Tiff,
    Webp,
    Exr,
    Dpx,
}

impl ImageSequenceFormat {
    pub const ALL: &'static [Self] = &[
        Self::Png,
        Self::Jpeg,
        Self::Tiff,
        Self::Webp,
        Self::Exr,
        Self::Dpx,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG (Lossless)",
            Self::Jpeg => "JPEG (HQ)",
            Self::Tiff => "TIFF (16-bit)",
            Self::Webp => "WebP",
            Self::Exr => "OpenEXR",
            Self::Dpx => "DPX (10-bit)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::Webp => "webp",
            Self::Exr => "exr",
            Self::Dpx => "dpx",
        }
    }

    pub fn ffmpeg_codec_args(self) -> Vec<String> {
        match self {
            Self::Png => vec!["-c:v".into(), "png".into()],
            Self::Jpeg => vec!["-c:v".into(), "mjpeg".into(), "-q:v".into(), "2".into()],
            Self::Tiff => vec![
                "-c:v".into(),
                "tiff".into(),
                "-pix_fmt".into(),
                "rgb48le".into(),
            ],
            Self::Webp => vec!["-c:v".into(), "libwebp".into(), "-q:v".into(), "90".into()],
            Self::Exr => vec!["-c:v".into(), "exr".into()],
            Self::Dpx => vec![
                "-c:v".into(),
                "dpx".into(),
                "-pix_fmt".into(),
                "gbrp10be".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSequenceImport {
    pub pattern_path: PathBuf,
    pub start_number: u32,
    pub frame_count: usize,
    pub fps: u32,
    pub extension: String,
}

impl ImageSequenceImport {
    pub fn estimated_duration(&self) -> f64 {
        if self.fps == 0 {
            return 1.0;
        }
        (self.frame_count as f64 / self.fps as f64).max(0.1)
    }

    pub fn short_badge(&self) -> String {
        format!("Seq {}f @ {}fps", self.frame_count, self.fps)
    }
}

const IMAGE_SEQ_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "tif", "tiff", "webp", "exr", "dpx"];

/// Detects a numbered image sequence from any frame inside its directory (e.g. `shot_0001.png`).
pub fn detect_image_sequence(sample_frame: &Path) -> Option<ImageSequenceImport> {
    let ext = sample_frame
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    if !IMAGE_SEQ_EXTENSIONS.contains(&ext.as_str()) {
        return None;
    }
    let stem = sample_frame.file_stem()?.to_str()?;
    let digit_start = stem
        .rfind(|c: char| !c.is_ascii_digit())
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix = &stem[..digit_start];
    let digits = &stem[digit_start..];
    if digits.is_empty() {
        return None;
    }
    let pad_width = digits.len();
    let dir = sample_frame.parent()?;

    let mut numbers: Vec<u32> = Vec::new();
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(e) = path.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !e.eq_ignore_ascii_case(&ext) {
            continue;
        }
        let Some(s) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(rest) = s.strip_prefix(prefix)
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_digit())
            && let Ok(n) = rest.parse::<u32>()
        {
            numbers.push(n);
        }
    }

    if numbers.is_empty() {
        return None;
    }
    numbers.sort_unstable();
    let start_number = numbers[0];
    let frame_count = numbers.len();
    let pattern_name = if pad_width > 1 {
        format!("{prefix}%0{pad_width}d.{ext}")
    } else {
        format!("{prefix}%d.{ext}")
    };

    Some(ImageSequenceImport {
        pattern_path: dir.join(pattern_name),
        start_number,
        frame_count,
        fps: 24,
        extension: ext,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DcpResolution {
    #[default]
    Flat2K,
    Scope2K,
    Flat4K,
    Scope4K,
}

impl DcpResolution {
    pub const ALL: &'static [Self] = &[
        Self::Flat2K,
        Self::Scope2K,
        Self::Flat4K,
        Self::Scope4K,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat2K => "2K Flat (1998×1080)",
            Self::Scope2K => "2K Scope (2048×858)",
            Self::Flat4K => "4K Flat (3996×2160)",
            Self::Scope4K => "4K Scope (4096×1716)",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Flat2K => (1998, 1080),
            Self::Scope2K => (2048, 858),
            Self::Flat4K => (3996, 2160),
            Self::Scope4K => (4096, 1716),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcpConfig {
    pub resolution: DcpResolution,
    pub fps: u32,
    pub max_bitrate_mbps: u32,
    pub content_title: String,
}

impl Default for DcpConfig {
    fn default() -> Self {
        Self {
            resolution: DcpResolution::Flat2K,
            fps: 24,
            max_bitrate_mbps: 200,
            content_title: "Aagedal_DCP".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImfProfile {
    #[default]
    App2eJ2k,
    Rdd45ProResHq,
    Rdd45ProRes4444,
}

impl ImfProfile {
    pub const ALL: &'static [Self] = &[
        Self::App2eJ2k,
        Self::Rdd45ProResHq,
        Self::Rdd45ProRes4444,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::App2eJ2k => "IMF App 2E (J2K)",
            Self::Rdd45ProResHq => "IMF RDD 45 (ProRes HQ)",
            Self::Rdd45ProRes4444 => "IMF RDD 45 (ProRes 4444)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImfConfig {
    pub profile: ImfProfile,
    pub content_title: String,
}

impl Default for ImfConfig {
    fn default() -> Self {
        Self {
            profile: ImfProfile::App2eJ2k,
            content_title: "Aagedal_IMF".to_string(),
        }
    }
}

/// Pure-Rust SHA-1 (RFC 3174) returning a Base64 digest for SMPTE DCP/IMF PKL manifests.
pub fn sha1_base64(data: &[u8]) -> String {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    digest[0..4].copy_from_slice(&h0.to_be_bytes());
    digest[4..8].copy_from_slice(&h1.to_be_bytes());
    digest[8..12].copy_from_slice(&h2.to_be_bytes());
    digest[12..16].copy_from_slice(&h3.to_be_bytes());
    digest[16..20].copy_from_slice(&h4.to_be_bytes());
    encode_base64(&digest)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub struct SmptePackageAsset {
    pub uuid: Uuid,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha1_b64: String,
    pub is_packing_list: bool,
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn build_volindex_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<VolumeIndex xmlns="http://www.smpte-ra.org/schemas/429-9/2007/AM">
  <Index>1</Index>
</VolumeIndex>
"#
    .to_string()
}

pub fn build_assetmap_xml(map_uuid: Uuid, assets: &[SmptePackageAsset]) -> String {
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<AssetMap xmlns="http://www.smpte-ra.org/schemas/429-9/2007/AM">
  <Id>urn:uuid:{map_uuid}</Id>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <VolumeCount>1</VolumeCount>
  <IssueDate>2026-12-03T00:00:00+00:00</IssueDate>
  <Issuer>Aagedal Media Converter</Issuer>
  <AssetList>
"#
    );
    for a in assets {
        let pkl_tag = if a.is_packing_list {
            "      <PackingList>true</PackingList>\n"
        } else {
            ""
        };
        out.push_str(&format!(
            "    <Asset>\n      <Id>urn:uuid:{}</Id>\n{pkl_tag}      <ChunkList>\n        <Chunk>\n          <Path>{}</Path>\n          <VolumeIndex>1</VolumeIndex>\n          <Offset>0</Offset>\n          <Length>{}</Length>\n        </Chunk>\n      </ChunkList>\n    </Asset>\n",
            a.uuid,
            xml_escape(&a.filename),
            a.size_bytes
        ));
    }
    out.push_str("  </AssetList>\n</AssetMap>\n");
    out
}

pub fn build_pkl_xml(pkl_uuid: Uuid, title: &str, assets: &[SmptePackageAsset]) -> String {
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<PackingList xmlns="http://www.smpte-ra.org/schemas/429-8/2007/PKL">
  <Id>urn:uuid:{pkl_uuid}</Id>
  <AnnotationText>{}</AnnotationText>
  <IssueDate>2026-12-03T00:00:00+00:00</IssueDate>
  <Issuer>Aagedal Media Converter</Issuer>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <AssetList>
"#,
        xml_escape(title)
    );
    for a in assets.iter().filter(|a| !a.is_packing_list) {
        out.push_str(&format!(
            "    <Asset>\n      <Id>urn:uuid:{}</Id>\n      <Hash>{}</Hash>\n      <Size>{}</Size>\n      <Type>{}</Type>\n      <OriginalFileName>{}</OriginalFileName>\n    </Asset>\n",
            a.uuid,
            a.sha1_b64,
            a.size_bytes,
            a.mime_type,
            xml_escape(&a.filename)
        ));
    }
    out.push_str("  </AssetList>\n</PackingList>\n");
    out
}

pub fn build_cpl_xml(
    cpl_uuid: Uuid,
    title: &str,
    fps: u32,
    duration_frames: u64,
    video_uuid: Uuid,
    audio_uuid: Option<Uuid>,
) -> String {
    let reel_uuid = Uuid::new_v4();
    let audio_block = match audio_uuid {
        Some(au) => format!(
            r#"          <MainSound>
            <Id>urn:uuid:{au}</Id>
            <EditRate>{fps} 1</EditRate>
            <IntrinsicDuration>{duration_frames}</IntrinsicDuration>
            <EntryPoint>0</EntryPoint>
            <Duration>{duration_frames}</Duration>
          </MainSound>
"#
        ),
        None => String::new(),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<CompositionPlaylist xmlns="http://www.smpte-ra.org/schemas/429-7/2006/CPL">
  <Id>urn:uuid:{cpl_uuid}</Id>
  <AnnotationText>{title}</AnnotationText>
  <IssueDate>2026-12-03T00:00:00+00:00</IssueDate>
  <Issuer>Aagedal Media Converter</Issuer>
  <Creator>Aagedal Media Converter 5.0</Creator>
  <ContentTitleText>{title}</ContentTitleText>
  <ContentKind>feature</ContentKind>
  <ReelList>
    <Reel>
      <Id>urn:uuid:{reel_uuid}</Id>
      <AssetList>
        <MainPicture>
          <Id>urn:uuid:{video_uuid}</Id>
          <EditRate>{fps} 1</EditRate>
          <IntrinsicDuration>{duration_frames}</IntrinsicDuration>
          <EntryPoint>0</EntryPoint>
          <Duration>{duration_frames}</Duration>
          <FrameRate>{fps} 1</FrameRate>
        </MainPicture>
{audio_block}      </AssetList>
    </Reel>
  </ReelList>
</CompositionPlaylist>
"#,
        title = xml_escape(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_rfc3174_sha1_base64() {
        // SHA-1("abc") = a9993e364706816aba3e25717850c26c9cd0d89d -> Base64 "qZk+NkcGgWq6PiVxeFDCbJzQ2J0="
        assert_eq!(sha1_base64(b"abc"), "qZk+NkcGgWq6PiVxeFDCbJzQ2J0=");
    }

    #[test]
    fn detects_numbered_image_sequence() {
        let dir = tempfile::tempdir().unwrap();
        for i in 1..=5 {
            std::fs::write(dir.path().join(format!("shot_{i:04}.png")), b"x").unwrap();
        }
        let seq = detect_image_sequence(&dir.path().join("shot_0003.png")).unwrap();
        assert_eq!(seq.start_number, 1);
        assert_eq!(seq.frame_count, 5);
        assert!(seq.pattern_path.ends_with("shot_%04d.png"));
    }
}
