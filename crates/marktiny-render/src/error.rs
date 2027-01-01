//! Error types for the CPU layout and rasterization engine.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by [`crate::CpuLayoutEngine`].
#[derive(Debug, Error)]
pub enum LayoutError {
    /// Viewport width or height was zero.
    #[error("invalid viewport dimensions: {width}x{height}")]
    InvalidViewport {
        /// Requested viewport width in physical pixels.
        width: u32,
        /// Requested viewport height in physical pixels.
        height: u32,
    },
    /// Failed to allocate the backing `tiny-skia` CPU pixel buffer.
    #[error("failed to allocate {width}x{height} CPU pixmap")]
    PixmapAllocation {
        /// Requested pixmap width.
        width: u32,
        /// Requested pixmap height.
        height: u32,
    },
    /// Failed to save a headless PNG frame to disk.
    #[error("failed to export PNG to '{path}': {reason}")]
    PngExport {
        /// Destination PNG path.
        path: PathBuf,
        /// Underlying encoder or I/O message.
        reason: String,
    },
}
