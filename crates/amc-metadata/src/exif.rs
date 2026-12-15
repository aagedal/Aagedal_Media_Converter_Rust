use crate::binary::{BinaryReader, Endianness};
use crate::error::{MetadataError, Result};
use serde::{Deserialize, Serialize};

/// Parsed EXIF metadata from TIFF / IFD0 / ExifIFD / GPS IFD blocks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExifData {
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    pub artist: Option<String>,
    pub copyright: Option<String>,
    pub date_time: Option<String>,
    pub date_time_original: Option<String>,
    pub orientation: Option<u16>,
    pub iso: Option<u32>,
    pub exposure_time: Option<String>,
    pub f_number: Option<f64>,
    pub focal_length_mm: Option<f64>,
    pub focal_length_35mm: Option<u16>,
    pub lens_make: Option<String>,
    pub lens_model: Option<String>,
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    pub gps_altitude: Option<f64>,
}

impl ExifData {
    pub fn is_empty(&self) -> bool {
        self.make.is_none()
            && self.model.is_none()
            && self.software.is_none()
            && self.artist.is_none()
            && self.copyright.is_none()
            && self.date_time.is_none()
            && self.date_time_original.is_none()
            && self.orientation.is_none()
            && self.iso.is_none()
            && self.exposure_time.is_none()
            && self.f_number.is_none()
            && self.focal_length_mm.is_none()
            && self.focal_length_35mm.is_none()
            && self.lens_make.is_none()
            && self.lens_model.is_none()
            && self.gps_latitude.is_none()
            && self.gps_longitude.is_none()
            && self.gps_altitude.is_none()
    }
}

/// Extracts an embedded XMP packet stored in TIFF IFD0 tag `0x02BC` (700).
pub fn extract_xmp_from_tiff(raw: &[u8]) -> Option<crate::xmp::XmpData> {
    let tiff = raw.strip_prefix(b"Exif\0\0").unwrap_or(raw);
    if tiff.len() < 8 {
        return None;
    }
    let endian = match &tiff[0..2] {
        b"II" => Endianness::Little,
        b"MM" => Endianness::Big,
        _ => return None,
    };
    let mut reader = BinaryReader::with_endian(tiff, endian);
    reader.skip(2).ok()?;
    if reader.read_u16().ok()? != 42 {
        return None;
    }
    let ifd0_offset = reader.read_u32().ok()? as usize;
    for entry in parse_ifd(tiff, endian, ifd0_offset) {
        if entry.tag == 0x02BC && entry.count > 0 && entry.count <= 8 * 1024 * 1024 {
            let offset = match endian {
                Endianness::Little => u32::from_le_bytes(entry.value_bytes) as usize,
                Endianness::Big => u32::from_be_bytes(entry.value_bytes) as usize,
            };
            let len = entry.count as usize;
            if let Some(slice) = tiff.get(offset..offset.saturating_add(len)) {
                let xml = String::from_utf8_lossy(slice);
                if let Ok(xmp) = crate::xmp::parse_xmp(&xml) {
                    return Some(xmp);
                }
            }
        }
    }
    None
}

/// Parses a TIFF/EXIF byte block (starting either with `Exif\0\0` or directly with `II`/`MM`).
pub fn parse_exif(raw: &[u8]) -> Result<ExifData> {
    let tiff = raw.strip_prefix(b"Exif\0\0").unwrap_or(raw);
    if tiff.len() < 8 {
        return Err(MetadataError::InvalidExif("TIFF header < 8 bytes".into()));
    }
    let endian = match &tiff[0..2] {
        b"II" => Endianness::Little,
        b"MM" => Endianness::Big,
        _ => return Err(MetadataError::InvalidExif("Invalid TIFF byte order".into())),
    };
    let mut reader = BinaryReader::with_endian(tiff, endian);
    reader.skip(2)?;
    let magic = reader.read_u16()?;
    if magic != 42 {
        return Err(MetadataError::InvalidExif(format!(
            "Unsupported TIFF magic {magic}"
        )));
    }
    let ifd0_offset = reader.read_u32()? as usize;

    let mut exif = ExifData::default();
    let mut exif_ifd_offset: Option<usize> = None;
    let mut gps_ifd_offset: Option<usize> = None;

    for entry in parse_ifd(tiff, endian, ifd0_offset) {
        match entry.tag {
            0x010F => exif.make = entry.read_ascii(tiff, endian),
            0x0110 => exif.model = entry.read_ascii(tiff, endian),
            0x0112 => exif.orientation = entry.as_u16(tiff, endian),
            0x0131 => exif.software = entry.read_ascii(tiff, endian),
            0x0132 => exif.date_time = entry.read_ascii(tiff, endian),
            0x013B => exif.artist = entry.read_ascii(tiff, endian),
            0x8298 => exif.copyright = entry.read_ascii(tiff, endian),
            0x8769 => exif_ifd_offset = entry.as_u32(tiff, endian).map(|v| v as usize),
            0x8825 => gps_ifd_offset = entry.as_u32(tiff, endian).map(|v| v as usize),
            _ => {}
        }
    }

    if let Some(off) = exif_ifd_offset {
        for entry in parse_ifd(tiff, endian, off) {
            match entry.tag {
                0x829A => {
                    if let Some((num, den)) = entry.as_urational(tiff, endian)
                        && den > 0
                    {
                        exif.exposure_time = if num == 1 && den > 1 {
                            Some(format!("1/{den}s"))
                        } else if num > 0 && num < den {
                            let ratio = den as f64 / num as f64;
                            let inv = ratio.round() as u64;
                            if inv >= 2 && (ratio - inv as f64).abs() < 0.05 {
                                Some(format!("1/{inv}s"))
                            } else {
                                Some(format!("{:.2}s", num as f64 / den as f64))
                            }
                        } else {
                            Some(format!("{:.2}s", num as f64 / den as f64))
                        };
                    }
                }
                0x829D => {
                    if let Some((num, den)) = entry.as_urational(tiff, endian)
                        && den > 0
                    {
                        exif.f_number = Some(num as f64 / den as f64);
                    }
                }
                0x8827 => {
                    exif.iso = if entry.field_type == 4 {
                        entry.as_u32(tiff, endian)
                    } else {
                        entry
                            .as_u16(tiff, endian)
                            .map(u32::from)
                            .or_else(|| entry.as_u32(tiff, endian))
                    };
                }
                0x9003 => exif.date_time_original = entry.read_ascii(tiff, endian),
                0x920A => {
                    if let Some((num, den)) = entry.as_urational(tiff, endian)
                        && den > 0
                    {
                        exif.focal_length_mm = Some(num as f64 / den as f64);
                    }
                }
                0xA405 => exif.focal_length_35mm = entry.as_u16(tiff, endian),
                0xA433 => exif.lens_make = entry.read_ascii(tiff, endian),
                0xA434 => exif.lens_model = entry.read_ascii(tiff, endian),
                _ => {}
            }
        }
    }

    if let Some(off) = gps_ifd_offset {
        let mut lat_ref = None;
        let mut lat_dms = None;
        let mut lon_ref = None;
        let mut lon_dms = None;
        let mut alt_ref = 0u8;
        let mut alt_val = None;

        for entry in parse_ifd(tiff, endian, off) {
            match entry.tag {
                0x0001 => lat_ref = entry.read_ascii(tiff, endian),
                0x0002 => lat_dms = entry.as_dms(tiff, endian),
                0x0003 => lon_ref = entry.read_ascii(tiff, endian),
                0x0004 => lon_dms = entry.as_dms(tiff, endian),
                0x0005 => {
                    alt_ref = entry.value_bytes[0];
                }
                0x0006 => {
                    if let Some((num, den)) = entry.as_urational(tiff, endian)
                        && den > 0
                    {
                        alt_val = Some(num as f64 / den as f64);
                    }
                }
                _ => {}
            }
        }

        if let Some(lat) = lat_dms {
            let sign = if lat_ref.as_deref() == Some("S") { -1.0 } else { 1.0 };
            exif.gps_latitude = Some(lat * sign);
        }
        if let Some(lon) = lon_dms {
            let sign = if lon_ref.as_deref() == Some("W") { -1.0 } else { 1.0 };
            exif.gps_longitude = Some(lon * sign);
        }
        if let Some(alt) = alt_val {
            exif.gps_altitude = Some(if alt_ref == 1 { -alt } else { alt });
        }
    }

    Ok(exif)
}

/// Extracts EXIF from JPEG `APP1` (`Exif\0\0`).
pub fn extract_exif_from_jpeg(data: &[u8]) -> Option<ExifData> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            break;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if pos + 2 > data.len() {
            break;
        }
        let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if len < 2 || pos + len > data.len() {
            break;
        }
        let payload = &data[pos + 2..pos + len];
        pos += len;
        if marker == 0xE1
            && payload.starts_with(b"Exif\0\0")
            && let Ok(parsed) = parse_exif(payload)
        {
            return Some(parsed);
        }
    }
    None
}

struct IfdEntry {
    tag: u16,
    field_type: u16,
    count: u32,
    value_bytes: [u8; 4],
}

impl IfdEntry {
    fn type_unit_size(&self) -> usize {
        match self.field_type {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => 1,
        }
    }

    fn data_slice<'a>(&'a self, tiff: &'a [u8], endian: Endianness) -> Option<&'a [u8]> {
        let total = (self.count as usize).checked_mul(self.type_unit_size())?;
        if total <= 4 {
            Some(&self.value_bytes[..total])
        } else {
            let offset = match endian {
                Endianness::Big => u32::from_be_bytes(self.value_bytes) as usize,
                Endianness::Little => u32::from_le_bytes(self.value_bytes) as usize,
            };
            let end = offset.checked_add(total)?;
            tiff.get(offset..end)
        }
    }
}

impl IfdEntry {
    fn read_ascii(&self, tiff: &[u8], endian: Endianness) -> Option<String> {
        let bytes = self.data_slice(tiff, endian)?;
        let clean = bytes.split(|&b| b == 0).next().unwrap_or(bytes);
        let s = String::from_utf8_lossy(clean).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn as_u16(&self, tiff: &[u8], endian: Endianness) -> Option<u16> {
        let bytes = self.data_slice(tiff, endian)?;
        if bytes.len() < 2 {
            return None;
        }
        Some(match endian {
            Endianness::Big => u16::from_be_bytes([bytes[0], bytes[1]]),
            Endianness::Little => u16::from_le_bytes([bytes[0], bytes[1]]),
        })
    }

    fn as_u32(&self, tiff: &[u8], endian: Endianness) -> Option<u32> {
        let bytes = self.data_slice(tiff, endian)?;
        if bytes.len() < 4 {
            return None;
        }
        Some(match endian {
            Endianness::Big => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            Endianness::Little => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        })
    }

    fn as_urational(&self, tiff: &[u8], endian: Endianness) -> Option<(u32, u32)> {
        let bytes = self.data_slice(tiff, endian)?;
        if bytes.len() < 8 {
            return None;
        }
        let mut r = BinaryReader::with_endian(bytes, endian);
        Some((r.read_u32().ok()?, r.read_u32().ok()?))
    }

    fn as_dms(&self, tiff: &[u8], endian: Endianness) -> Option<f64> {
        let bytes = self.data_slice(tiff, endian)?;
        if bytes.len() < 24 {
            return None;
        }
        let mut r = BinaryReader::with_endian(bytes, endian);
        let mut vals = [0.0f64; 3];
        for v in &mut vals {
            let num = r.read_u32().ok()? as f64;
            let den = r.read_u32().ok()? as f64;
            if den == 0.0 {
                return None;
            }
            *v = num / den;
        }
        Some(vals[0] + vals[1] / 60.0 + vals[2] / 3600.0)
    }
}

fn parse_ifd(tiff: &[u8], endian: Endianness, offset: usize) -> Vec<IfdEntry> {
    let mut entries = Vec::new();
    let mut reader = BinaryReader::with_endian(tiff, endian);
    if reader.seek(offset).is_err() {
        return entries;
    }
    let Ok(count) = reader.read_u16() else {
        return entries;
    };
    let max_entries = (count as usize).min(512);
    for _ in 0..max_entries {
        let Ok(tag) = reader.read_u16() else { break };
        let Ok(field_type) = reader.read_u16() else {
            break;
        };
        let Ok(val_count) = reader.read_u32() else {
            break;
        };
        let Ok(value_bytes) = reader.read_array::<4>() else {
            break;
        };
        entries.push(IfdEntry {
            tag,
            field_type,
            count: val_count,
            value_bytes,
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_ifd_entry(buf: &mut Vec<u8>, tag: u16, field_type: u16, count: u32, val: [u8; 4]) {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&field_type.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        buf.extend_from_slice(&val);
    }

    #[test]
    fn parses_little_endian_tiff_with_exif_and_gps() {
        // Build a synthetic TIFF block with IFD0 (Make, Model, ExifIFD ptr, GPS IFD ptr)
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at offset 8

        // IFD0: 4 entries -> 2 + 4*12 + 4 = 54 bytes (ends at offset 62)
        let make_str = b"SONY\0";
        let model_str = b"ILCE-7SM3\0";
        let make_off: u32 = 62;
        let model_off: u32 = make_off + make_str.len() as u32;
        let exif_ifd_off: u32 = (model_off + model_str.len() as u32 + 1) & !1;
        // ExifIFD: 2 entries (ISO, FNumber) -> 2 + 24 + 4 = 30 bytes
        let fnum_off: u32 = exif_ifd_off + 30;
        let gps_ifd_off: u32 = fnum_off + 8;
        // GPS IFD: 4 entries (LatRef, Lat, LonRef, Lon) -> 2 + 48 + 4 = 54 bytes
        let lat_off: u32 = gps_ifd_off + 54;
        let lon_off: u32 = lat_off + 24;

        tiff.extend_from_slice(&4u16.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x010F, 2, make_str.len() as u32, make_off.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x0110, 2, model_str.len() as u32, model_off.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x8769, 4, 1, exif_ifd_off.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x8825, 4, 1, gps_ifd_off.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

        assert_eq!(tiff.len(), make_off as usize);
        tiff.extend_from_slice(make_str);
        assert_eq!(tiff.len(), model_off as usize);
        tiff.extend_from_slice(model_str);
        while tiff.len() < exif_ifd_off as usize {
            tiff.push(0);
        }

        // ExifIFD
        tiff.extend_from_slice(&2u16.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x8827, 3, 1, [0x20, 0x03, 0, 0]); // ISO 800 (u16 LE)
        push_ifd_entry(&mut tiff, 0x829D, 5, 1, fnum_off.to_le_bytes()); // FNumber 28/10 = f/2.8
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), fnum_off as usize);
        tiff.extend_from_slice(&28u32.to_le_bytes());
        tiff.extend_from_slice(&10u32.to_le_bytes());

        // GPS IFD: 59 deg 54 min 50 sec N, 10 deg 45 min 8 sec E (Oslo)
        assert_eq!(tiff.len(), gps_ifd_off as usize);
        tiff.extend_from_slice(&4u16.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x0001, 2, 2, *b"N\0\0\0");
        push_ifd_entry(&mut tiff, 0x0002, 5, 3, lat_off.to_le_bytes());
        push_ifd_entry(&mut tiff, 0x0003, 2, 2, *b"E\0\0\0");
        push_ifd_entry(&mut tiff, 0x0004, 5, 3, lon_off.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());

        assert_eq!(tiff.len(), lat_off as usize);
        for (n, d) in [(59u32, 1u32), (54, 1), (50, 1)] {
            tiff.extend_from_slice(&n.to_le_bytes());
            tiff.extend_from_slice(&d.to_le_bytes());
        }
        assert_eq!(tiff.len(), lon_off as usize);
        for (n, d) in [(10u32, 1u32), (45, 1), (8, 1)] {
            tiff.extend_from_slice(&n.to_le_bytes());
            tiff.extend_from_slice(&d.to_le_bytes());
        }

        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let exif = parse_exif(&app1).unwrap();
        assert_eq!(exif.make.as_deref(), Some("SONY"));
        assert_eq!(exif.model.as_deref(), Some("ILCE-7SM3"));
        assert_eq!(exif.iso, Some(800));
        assert!((exif.f_number.unwrap() - 2.8).abs() < 1e-6);
        assert!((exif.gps_latitude.unwrap() - 59.913888).abs() < 1e-4);
        assert!((exif.gps_longitude.unwrap() - 10.752222).abs() < 1e-4);
    }
}
