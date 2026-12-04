use thiserror::Error;

/// Errors produced while reading or writing media metadata.
#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Unexpected end of data (needed {needed} bytes at offset {offset}, remaining {remaining})")]
    UnexpectedEof {
        offset: usize,
        needed: usize,
        remaining: usize,
    },
    #[error("Unsupported or unrecognized media format")]
    UnsupportedFormat,
    #[error("Invalid container structure: {0}")]
    InvalidContainer(String),
    #[error("Invalid JUMBF structure: {0}")]
    InvalidJumbf(String),
    #[error("Invalid CBOR payload: {0}")]
    InvalidCbor(String),
    #[error("Invalid EXIF/TIFF structure: {0}")]
    InvalidExif(String),
    #[error("Invalid XMP/XML payload: {0}")]
    InvalidXmp(String),
    #[error("Nesting depth limit exceeded ({0})")]
    DepthLimitExceeded(usize),
}

pub type Result<T> = std::result::Result<T, MetadataError>;
