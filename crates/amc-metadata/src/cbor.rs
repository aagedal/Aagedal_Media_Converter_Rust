use crate::binary::BinaryReader;
use crate::error::{MetadataError, Result};
use serde::{Deserialize, Serialize};

const MAX_CBOR_DEPTH: usize = 64;
const MAX_CBOR_ITEMS: usize = 250_000;
const MAX_CBOR_PREALLOC: usize = 1024;

/// Decoded RFC 8949 CBOR value (used extensively in C2PA claims, assertions, and COSE envelopes).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CborValue {
    Unsigned(u64),
    Negative(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CborValue>),
    Map(Vec<(CborValue, CborValue)>),
    Tag(u64, Box<CborValue>),
    Bool(bool),
    Null,
    Float(f64),
}

impl CborValue {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            Self::Tag(_, inner) => inner.as_text(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            Self::Tag(_, inner) => inner.as_bytes(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[CborValue]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            Self::Tag(_, inner) => inner.as_array(),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(CborValue, CborValue)]> {
        match self {
            Self::Map(m) => Some(m.as_slice()),
            Self::Tag(_, inner) => inner.as_map(),
            _ => None,
        }
    }

    pub fn get_str(&self, key: &str) -> Option<&CborValue> {
        let map = self.as_map()?;
        map.iter()
            .find(|(k, _)| k.as_text() == Some(key))
            .map(|(_, v)| v)
    }

    pub fn get_int(&self, key: i64) -> Option<&CborValue> {
        let map = self.as_map()?;
        map.iter()
            .find(|(k, _)| match k {
                CborValue::Unsigned(u) => key >= 0 && *u == key as u64,
                CborValue::Negative(n) => *n == key as i128,
                _ => false,
            })
            .map(|(_, v)| v)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Unsigned(u) => Some(*u),
            _ => None,
        }
    }
}

/// Decodes a single CBOR item from `data`.
pub fn decode_cbor(data: &[u8]) -> Result<CborValue> {
    let mut reader = BinaryReader::new(data);
    let mut budget = MAX_CBOR_ITEMS;
    decode_item(&mut reader, 0, &mut budget)
}

fn read_additional(reader: &mut BinaryReader<'_>, add: u8) -> Result<u64> {
    match add {
        0..=23 => Ok(add as u64),
        24 => Ok(reader.read_u8()? as u64),
        25 => Ok(reader.read_u16_be()? as u64),
        26 => Ok(reader.read_u32_be()? as u64),
        27 => reader.read_u64_be(),
        _ => Err(MetadataError::InvalidCbor(format!(
            "Unsupported CBOR additional info {add}"
        ))),
    }
}

fn decode_f16(bits: u16) -> f64 {
    let sign = if (bits & 0x8000) != 0 { -1.0 } else { 1.0 };
    let exp = ((bits >> 10) & 0x1F) as i32;
    let mant = (bits & 0x03FF) as f64;
    if exp == 0 {
        sign * (2.0_f64).powi(-14) * (mant / 1024.0)
    } else if exp == 31 {
        if mant == 0.0 {
            sign * f64::INFINITY
        } else {
            f64::NAN
        }
    } else {
        sign * (2.0_f64).powi(exp - 15) * (1.0 + mant / 1024.0)
    }
}

fn decode_item(
    reader: &mut BinaryReader<'_>,
    depth: usize,
    budget: &mut usize,
) -> Result<CborValue> {
    if depth > MAX_CBOR_DEPTH {
        return Err(MetadataError::DepthLimitExceeded(MAX_CBOR_DEPTH));
    }
    if *budget == 0 {
        return Err(MetadataError::InvalidCbor(
            "CBOR item limit exceeded".into(),
        ));
    }
    *budget -= 1;
    let initial = reader.read_u8()?;
    let major = initial >> 5;
    let add = initial & 0x1F;

    match major {
        0 => Ok(CborValue::Unsigned(read_additional(reader, add)?)),
        1 => {
            let n = read_additional(reader, add)?;
            Ok(CborValue::Negative(-1i128 - (n as i128)))
        }
        2 => {
            if add == 31 {
                // Indefinite-length byte string (must terminate with 0xFF break)
                let mut out = Vec::new();
                let mut closed = false;
                while reader.remaining() > 0 {
                    let peek = reader.remaining_slice()[0];
                    if peek == 0xFF {
                        reader.read_u8()?;
                        closed = true;
                        break;
                    }
                    let chunk = decode_item(reader, depth + 1, budget)?;
                    if let CborValue::Bytes(b) = chunk {
                        out.extend_from_slice(&b);
                    } else {
                        return Err(MetadataError::InvalidCbor(
                            "Non-bytes chunk in indefinite byte string".into(),
                        ));
                    }
                }
                if !closed {
                    return Err(MetadataError::InvalidCbor(
                        "Unterminated indefinite byte string".into(),
                    ));
                }
                Ok(CborValue::Bytes(out))
            } else {
                let len = usize::try_from(read_additional(reader, add)?)
                    .map_err(|_| MetadataError::InvalidCbor("Byte string too large".into()))?;
                Ok(CborValue::Bytes(reader.read_bytes(len)?.to_vec()))
            }
        }
        3 => {
            if add == 31 {
                let mut out = String::new();
                let mut closed = false;
                while reader.remaining() > 0 {
                    let peek = reader.remaining_slice()[0];
                    if peek == 0xFF {
                        reader.read_u8()?;
                        closed = true;
                        break;
                    }
                    let chunk = decode_item(reader, depth + 1, budget)?;
                    if let CborValue::Text(s) = chunk {
                        out.push_str(&s);
                    } else {
                        return Err(MetadataError::InvalidCbor(
                            "Non-text chunk in indefinite text string".into(),
                        ));
                    }
                }
                if !closed {
                    return Err(MetadataError::InvalidCbor(
                        "Unterminated indefinite text string".into(),
                    ));
                }
                Ok(CborValue::Text(out))
            } else {
                let len = usize::try_from(read_additional(reader, add)?)
                    .map_err(|_| MetadataError::InvalidCbor("Text string too large".into()))?;
                let bytes = reader.read_bytes(len)?;
                Ok(CborValue::Text(
                    String::from_utf8_lossy(bytes).into_owned(),
                ))
            }
        }
        4 => {
            let mut items = Vec::new();
            if add == 31 {
                let mut closed = false;
                while reader.remaining() > 0 {
                    if reader.remaining_slice()[0] == 0xFF {
                        reader.read_u8()?;
                        closed = true;
                        break;
                    }
                    items.push(decode_item(reader, depth + 1, budget)?);
                }
                if !closed {
                    return Err(MetadataError::InvalidCbor(
                        "Unterminated indefinite array".into(),
                    ));
                }
            } else {
                let len = usize::try_from(read_additional(reader, add)?)
                    .map_err(|_| MetadataError::InvalidCbor("Array too large".into()))?;
                if len > reader.remaining() {
                    return Err(MetadataError::InvalidCbor(
                        "CBOR array length exceeds remaining input".into(),
                    ));
                }
                items.reserve(len.min(MAX_CBOR_PREALLOC));
                for _ in 0..len {
                    items.push(decode_item(reader, depth + 1, budget)?);
                }
            }
            Ok(CborValue::Array(items))
        }
        5 => {
            let mut pairs = Vec::new();
            if add == 31 {
                let mut closed = false;
                while reader.remaining() > 0 {
                    if reader.remaining_slice()[0] == 0xFF {
                        reader.read_u8()?;
                        closed = true;
                        break;
                    }
                    let k = decode_item(reader, depth + 1, budget)?;
                    let v = decode_item(reader, depth + 1, budget)?;
                    pairs.push((k, v));
                }
                if !closed {
                    return Err(MetadataError::InvalidCbor(
                        "Unterminated indefinite map".into(),
                    ));
                }
            } else {
                let len = usize::try_from(read_additional(reader, add)?)
                    .map_err(|_| MetadataError::InvalidCbor("Map too large".into()))?;
                if len > reader.remaining() / 2 {
                    return Err(MetadataError::InvalidCbor(
                        "CBOR map length exceeds remaining input".into(),
                    ));
                }
                pairs.reserve(len.min(MAX_CBOR_PREALLOC));
                for _ in 0..len {
                    let k = decode_item(reader, depth + 1, budget)?;
                    let v = decode_item(reader, depth + 1, budget)?;
                    pairs.push((k, v));
                }
            }
            Ok(CborValue::Map(pairs))
        }
        6 => {
            let tag = read_additional(reader, add)?;
            let inner = decode_item(reader, depth + 1, budget)?;
            Ok(CborValue::Tag(tag, Box::new(inner)))
        }
        7 => match add {
            0..=19 => Ok(CborValue::Null),
            20 => Ok(CborValue::Bool(false)),
            21 => Ok(CborValue::Bool(true)),
            22 | 23 => Ok(CborValue::Null),
            24 => {
                let _simple = reader.read_u8()?;
                Ok(CborValue::Null)
            }
            25 => Ok(CborValue::Float(decode_f16(reader.read_u16_be()?))),
            26 => Ok(CborValue::Float(reader.read_f32()? as f64)),
            27 => Ok(CborValue::Float(reader.read_f64()?)),
            _ => Err(MetadataError::InvalidCbor(format!(
                "Invalid CBOR simple/break additional info: {add}"
            ))),
        },
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_cbor_map_with_text_ints_and_arrays() {
        // { "dc:title": "Clip", "n": -5, "ok": true, "arr": [1, 2] }
        let mut bytes = Vec::new();
        bytes.push(0xA4); // map(4)
        bytes.push(0x68); // text(8)
        bytes.extend_from_slice(b"dc:title");
        bytes.push(0x64); // text(4)
        bytes.extend_from_slice(b"Clip");
        bytes.push(0x61); // text(1)
        bytes.extend_from_slice(b"n");
        bytes.push(0x24); // -5
        bytes.push(0x62); // text(2)
        bytes.extend_from_slice(b"ok");
        bytes.push(0xF5); // true
        bytes.push(0x63); // text(3)
        bytes.extend_from_slice(b"arr");
        bytes.extend_from_slice(&[0x82, 0x01, 0x02]); // [1, 2]

        let val = decode_cbor(&bytes).unwrap();
        assert_eq!(val.get_str("dc:title").and_then(CborValue::as_text), Some("Clip"));
        assert_eq!(val.get_str("n"), Some(&CborValue::Negative(-5)));
        assert_eq!(val.get_str("ok").and_then(CborValue::as_bool), Some(true));
        assert_eq!(val.get_str("arr").and_then(CborValue::as_array).unwrap().len(), 2);
    }

    #[test]
    fn rejects_unterminated_indefinite_items_and_stray_break() {
        // Unterminated indefinite array: [1, 2 (missing 0xFF)
        assert!(decode_cbor(&[0x9F, 0x01, 0x02]).is_err());
        // Odd-length indefinite map: { "a": <break> }
        assert!(decode_cbor(&[0xBF, 0x61, b'a', 0xFF]).is_err());
        // Properly terminated indefinite map: { "a": 1 }
        let val = decode_cbor(&[0xBF, 0x61, b'a', 0x01, 0xFF]).unwrap();
        assert_eq!(val.get_str("a"), Some(&CborValue::Unsigned(1)));
    }

    #[test]
    fn enforces_cbor_item_budget_against_amplification() {
        // An indefinite array of > MAX_CBOR_ITEMS 1-byte unsigned ints must be rejected cleanly.
        let mut bytes = Vec::with_capacity(MAX_CBOR_ITEMS + 10);
        bytes.push(0x9F);
        bytes.resize(MAX_CBOR_ITEMS + 5, 0x01);
        bytes.push(0xFF);
        assert!(decode_cbor(&bytes).is_err());
    }
}
