//! Pure-Rust CPU vector and typography layout engine powered by `cosmic-text` and `tiny-skia`.
//!
//! Designed with zero GPU dependencies, zero `unsafe` code, `ScrollAnchor` block-anchored
//! scrolling, an `O(visible)` virtualized viewport and TOC sidebar, a 96-block bounded LRU
//! shaping cache, hit-testing, and headless PNG export.

pub mod cache;
pub mod engine;
pub mod error;
pub mod hit;
pub mod paint;
pub mod state;

pub use cache::DEFAULT_BLOCK_CACHE_CAP;
pub use engine::CpuLayoutEngine;
pub use error::LayoutError;
pub use hit::{FrameLayout, HitAction, HitRegion, RectF};
pub use state::{INSTANT_SEARCH_MAX_BYTES, ScrollAnchor, ViewerState};
