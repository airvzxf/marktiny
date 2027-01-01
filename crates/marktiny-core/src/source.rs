//! Safe UTF-8 document storage supporting files on disk and in-memory buffers (`stdin`).

use std::ops::Range;
use std::path::Path;

use crate::error::CoreError;

/// Validated UTF-8 Markdown source buffer (100% safe Rust, zero `unsafe`).
#[derive(Debug, Clone)]
pub struct DocumentSource {
    bytes: Vec<u8>,
}

impl DocumentSource {
    /// Reads and validates a UTF-8 Markdown file from `path`.
    pub fn from_path(path: &Path) -> Result<Self, CoreError> {
        let bytes = std::fs::read(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_bytes(bytes)
    }

    /// Validates an in-memory UTF-8 byte vector (such as `stdin` or test fixtures).
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, CoreError> {
        if let Err(err) = std::str::from_utf8(&bytes) {
            return Err(CoreError::InvalidUtf8 {
                offset: err.valid_up_to(),
            });
        }
        Ok(Self { bytes })
    }

    /// Returns the raw backing bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the entire validated UTF-8 document as `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Already validated on construction; fallback to empty string keeps 0 unsafe and 0 unwrap.
        std::str::from_utf8(&self.bytes).unwrap_or("")
    }

    /// Returns the total byte length of the document.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Returns `true` if the document contains zero bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Safely slices a UTF-8 range without ever panicking on out-of-bounds or mid-codepoint offsets.
    #[must_use]
    pub fn slice_str(&self, range: Range<usize>) -> Option<&str> {
        let raw = self.bytes.get(range)?;
        std::str::from_utf8(raw).ok()
    }

    /// Safely slices raw bytes without panicking.
    #[must_use]
    pub fn slice_bytes(&self, range: Range<usize>) -> Option<&[u8]> {
        self.bytes.get(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_utf8_with_exact_offset() {
        let err = DocumentSource::from_bytes(vec![b'h', b'i', 0xFF, b'!']);
        assert!(matches!(err, Err(CoreError::InvalidUtf8 { offset: 2 })));
    }

    #[test]
    fn mid_codepoint_slice_returns_none_instead_of_panicking()
    -> Result<(), Box<dyn std::error::Error>> {
        let src = DocumentSource::from_bytes("Diseño — evaluación".as_bytes().to_vec())?;
        // Byte 4 is inside 'ñ' (bytes 4..6? 'D'=0,'i'=1,'s'=2,'e'=3,'ñ'=4..6)
        assert!(src.slice_str(0..5).is_none());
        assert_eq!(src.slice_str(0..6), Some("Diseñ"));
        assert!(src.slice_str(0..999).is_none());
        Ok(())
    }
}
