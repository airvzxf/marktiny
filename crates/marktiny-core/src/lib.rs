//! Pure-Rust, 100% safe Markdown indexing, lazy block parsing, Unicode search,
//! KDE Breeze palette loading, and flat INI configuration.

pub mod config;
pub mod error;
pub mod index;
pub mod palette;
pub mod parser;
pub mod search;
pub mod source;

pub use config::ViewerConfig;
pub use error::CoreError;
pub use index::{BlockEntry, ChunkKind, DocumentIndex, TocItem, active_toc_index};
pub use palette::{BreezePalette, Rgb};
pub use parser::{
    AlertKind, InlineStyle, ListItem, ParsedBlock, TableAlignment, TextSpan, parse_block,
    plain_text_for_copy,
};
pub use search::{SearchHit, find_unicode_match_ranges, search_document};
pub use source::DocumentSource;
