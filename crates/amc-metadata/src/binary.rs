use crate::error::{MetadataError, Result};
use std::io::{Read, Seek, SeekFrom};

/// Byte order for binary reads and writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endianness {
    Big,
    Little,
}

/// Safe, bounds-checked cursor over an in-memory byte slice.
#[derive(Debug, Clone)]
pub struct BinaryReader<'a> {
    data: &'a [u8],
    offset: usize,
    endian: Endianness,
}

impl<'a> BinaryReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            offset: 0,
            endian: Endianness::Big,
        }
    }

    pub fn with_endian(data: &'a [u8], endian: Endianness) -> Self {
        Self {
            data,
            offset: 0,
            endian,
        }
    }

    pub fn endian(&self) -> Endianness {
        self.endian
    }

    pub fn set_endian(&mut self, endian: Endianness) {
        self.endian = endian;
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    pub fn remaining_slice(&self) -> &'a [u8] {
        &self.data[self.offset..]
    }

    pub fn seek(&mut self, pos: usize) -> Result<()> {
        if pos > self.data.len() {
            return Err(MetadataError::UnexpectedEof {
                offset: pos,
                needed: 0,
                remaining: 0,
            });
        }
        self.offset = pos;
        Ok(())
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        let next = self
            .offset
            .checked_add(n)
            .ok_or(MetadataError::UnexpectedEof {
                offset: self.offset,
                needed: n,
                remaining: self.remaining(),
            })?;
        if next > self.data.len() {
            return Err(MetadataError::UnexpectedEof {
                offset: self.offset,
                needed: n,
                remaining: self.remaining(),
            });
        }
        self.offset = next;
        Ok(())
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(n)
            .ok_or(MetadataError::UnexpectedEof {
                offset: self.offset,
                needed: n,
                remaining: self.remaining(),
            })?;
        if end > self.data.len() {
            return Err(MetadataError::UnexpectedEof {
                offset: self.offset,
                needed: n,
                remaining: self.remaining(),
            });
        }
        let slice = &self.data[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    pub fn read_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let slice = self.read_bytes(N)?;
        let mut arr = [0u8; N];
        arr.copy_from_slice(slice);
        Ok(arr)
    }

    pub fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_array::<1>()?[0])
    }

    pub fn read_i8(&mut self) -> Result<i8> {
        Ok(self.read_u8()? as i8)
    }

    pub fn read_u16_be(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.read_array::<2>()?))
    }

    pub fn read_u16_le(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.read_array::<2>()?))
    }

    pub fn read_u16(&mut self) -> Result<u16> {
        match self.endian {
            Endianness::Big => self.read_u16_be(),
            Endianness::Little => self.read_u16_le(),
        }
    }

    pub fn read_i16(&mut self) -> Result<i16> {
        Ok(self.read_u16()? as i16)
    }

    pub fn read_u32_be(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.read_array::<4>()?))
    }

    pub fn read_u32_le(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.read_array::<4>()?))
    }

    pub fn read_u32(&mut self) -> Result<u32> {
        match self.endian {
            Endianness::Big => self.read_u32_be(),
            Endianness::Little => self.read_u32_le(),
        }
    }

    pub fn read_i32(&mut self) -> Result<i32> {
        Ok(self.read_u32()? as i32)
    }

    pub fn read_u64_be(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.read_array::<8>()?))
    }

    pub fn read_u64_le(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.read_array::<8>()?))
    }

    pub fn read_u64(&mut self) -> Result<u64> {
        match self.endian {
            Endianness::Big => self.read_u64_be(),
            Endianness::Little => self.read_u64_le(),
        }
    }

    pub fn read_f32(&mut self) -> Result<f32> {
        let b = self.read_array::<4>()?;
        Ok(match self.endian {
            Endianness::Big => f32::from_be_bytes(b),
            Endianness::Little => f32::from_le_bytes(b),
        })
    }

    pub fn read_f64(&mut self) -> Result<f64> {
        let b = self.read_array::<8>()?;
        Ok(match self.endian {
            Endianness::Big => f64::from_be_bytes(b),
            Endianness::Little => f64::from_le_bytes(b),
        })
    }

    pub fn read_fourcc(&mut self) -> Result<[u8; 4]> {
        self.read_array::<4>()
    }

    pub fn read_c_string(&mut self) -> Result<String> {
        let start = self.offset;
        while self.offset < self.data.len() && self.data[self.offset] != 0 {
            self.offset += 1;
        }
        let s = String::from_utf8_lossy(&self.data[start..self.offset]).into_owned();
        if self.offset < self.data.len() {
            self.offset += 1; // consume NUL
        }
        Ok(s)
    }
}

/// Growable binary encoder for constructing container boxes and metadata blocks.
#[derive(Debug, Clone, Default)]
pub struct BinaryWriter {
    buf: Vec<u8>,
}

impl BinaryWriter {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_u16_be(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u32_be(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_u64_be(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    /// Writes a standard ISO-BMFF box (`size + fourcc + payload`), using a 64-bit largesize
    /// header automatically if payload + 8 exceeds `u32::MAX`.
    pub fn write_iso_box(&mut self, box_type: &[u8; 4], payload: &[u8]) {
        let total = payload.len() as u64 + 8;
        if total <= u32::MAX as u64 {
            self.write_u32_be(total as u32);
            self.write_bytes(box_type);
        } else {
            self.write_u32_be(1);
            self.write_bytes(box_type);
            self.write_u64_be(payload.len() as u64 + 16);
        }
        self.write_bytes(payload);
    }

    /// Writes an ISO-BMFF `uuid` box (`size + "uuid" + 16-byte uuid + payload`).
    pub fn write_uuid_box(&mut self, uuid: &[u8; 16], payload: &[u8]) {
        let total = payload.len() as u64 + 24;
        if total <= u32::MAX as u64 {
            self.write_u32_be(total as u32);
            self.write_bytes(b"uuid");
        } else {
            self.write_u32_be(1);
            self.write_bytes(b"uuid");
            self.write_u64_be(payload.len() as u64 + 32);
        }
        self.write_bytes(uuid);
        self.write_bytes(payload);
    }
}

/// Standard IEEE 802.3 CRC-32 (used by PNG chunks and ZIP/ISOBMFF integrity checks).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// A parsed ISO Base Media File Format (ISOBMFF / QuickTime) box slice.
#[derive(Debug, Clone)]
pub struct IsoBox<'a> {
    pub box_type: [u8; 4],
    pub uuid: Option<[u8; 16]>,
    pub offset: usize,
    pub total_size: usize,
    pub data: &'a [u8],
}

impl<'a> IsoBox<'a> {
    pub fn type_str(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.box_type)
    }
}

/// Parses sequential ISO-BMFF boxes from an in-memory slice (handles 32-bit size, 64-bit
/// extended size, size==0 to end-of-buffer, and 16-byte `uuid` extended box types).
pub fn parse_iso_boxes(data: &[u8]) -> Result<Vec<IsoBox<'_>>> {
    let mut boxes = Vec::new();
    const MAX_ISO_BOXES: usize = 65_536;
    let mut offset = 0usize;

    while offset + 8 <= data.len() && boxes.len() < MAX_ISO_BOXES {
        let size32 = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as u64;
        let box_type = [
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ];

        let (total_size_u64, mut header_len) = match size32 {
            0 => ((data.len() - offset) as u64, 8usize),
            1 => {
                if offset + 16 > data.len() {
                    break;
                }
                let size64 = u64::from_be_bytes([
                    data[offset + 8],
                    data[offset + 9],
                    data[offset + 10],
                    data[offset + 11],
                    data[offset + 12],
                    data[offset + 13],
                    data[offset + 14],
                    data[offset + 15],
                ]);
                (size64, 16usize)
            }
            n => (n, 8usize),
        };

        if total_size_u64 < header_len as u64 {
            break;
        }
        let Ok(total_size) = usize::try_from(total_size_u64) else {
            break;
        };
        let end = offset.saturating_add(total_size).min(data.len());
        if end < offset + header_len {
            break;
        }

        let uuid = if &box_type == b"uuid" {
            if offset + header_len + 16 > end {
                break;
            }
            let mut u = [0u8; 16];
            u.copy_from_slice(&data[offset + header_len..offset + header_len + 16]);
            header_len += 16;
            Some(u)
        } else {
            None
        };

        boxes.push(IsoBox {
            box_type,
            uuid,
            offset,
            total_size: end - offset,
            data: &data[offset + header_len..end],
        });

        if end <= offset {
            break;
        }
        offset = end;
    }

    Ok(boxes)
}

/// Header descriptor for a top-level ISO-BMFF box scanned from a seekable file stream
/// (avoids reading multi-GB `mdat` payloads into RAM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamBoxHeader {
    pub box_type: [u8; 4],
    pub uuid: Option<[u8; 16]>,
    /// File offset where the box begins (including header).
    pub file_offset: u64,
    /// File offset where the box payload begins.
    pub payload_offset: u64,
    /// Byte length of the payload.
    pub payload_size: u64,
    /// Total box byte length (header + payload).
    pub total_size: u64,
}

/// Scans top-level ISO-BMFF box headers across `[start_offset, end_offset)` in a seekable stream
/// in O(number of top-level boxes) without loading `mdat` into memory.
pub fn scan_stream_boxes<R: Read + Seek>(
    reader: &mut R,
    start_offset: u64,
    end_offset: u64,
) -> Result<Vec<StreamBoxHeader>> {
    const MAX_ISO_BOXES: usize = 65_536;
    let mut headers = Vec::new();
    let mut pos = start_offset;

    while pos + 8 <= end_offset && headers.len() < MAX_ISO_BOXES {
        reader.seek(SeekFrom::Start(pos))?;
        let mut hdr = [0u8; 8];
        if reader.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

        let (total_size, mut header_len) = match size32 {
            0 => (end_offset - pos, 8u64),
            1 => {
                if pos + 16 > end_offset {
                    break;
                }
                let mut ext = [0u8; 8];
                reader.read_exact(&mut ext)?;
                (u64::from_be_bytes(ext), 16u64)
            }
            n => (n, 8u64),
        };

        if total_size < header_len || pos.saturating_add(total_size) > end_offset {
            // Clamp truncated trailing box if reasonable, otherwise stop scanning.
            if total_size < header_len {
                break;
            }
            let clamped = end_offset - pos;
            if clamped < header_len {
                break;
            }
            let uuid = if &box_type == b"uuid" && clamped >= header_len + 16 {
                let mut u = [0u8; 16];
                reader.read_exact(&mut u)?;
                header_len += 16;
                Some(u)
            } else {
                None
            };
            headers.push(StreamBoxHeader {
                box_type,
                uuid,
                file_offset: pos,
                payload_offset: pos + header_len,
                payload_size: clamped - header_len,
                total_size: clamped,
            });
            break;
        }

        let uuid = if &box_type == b"uuid" {
            if total_size < header_len + 16 {
                break;
            }
            let mut u = [0u8; 16];
            reader.read_exact(&mut u)?;
            header_len += 16;
            Some(u)
        } else {
            None
        };

        headers.push(StreamBoxHeader {
            box_type,
            uuid,
            file_offset: pos,
            payload_offset: pos + header_len,
            payload_size: total_size - header_len,
            total_size,
        });

        pos += total_size;
    }

    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn round_trips_iso_and_uuid_boxes() {
        let mut w = BinaryWriter::new();
        w.write_iso_box(b"ftyp", b"isom\0\0\x02\0isommp41");
        let uuid = [1u8; 16];
        w.write_uuid_box(&uuid, b"hello-uuid");

        let boxes = parse_iso_boxes(w.as_slice()).unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(&boxes[0].box_type, b"ftyp");
        assert_eq!(boxes[1].uuid, Some(uuid));
        assert_eq!(boxes[1].data, b"hello-uuid");
    }
}
