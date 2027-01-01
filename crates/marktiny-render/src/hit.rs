//! Interactive hit-test regions and continuous scroll metrics emitted per CPU frame.

use std::ops::Range;

/// Axis-aligned rectangle in physical pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    /// Left edge X coordinate.
    pub x: f32,
    /// Top edge Y coordinate.
    pub y: f32,
    /// Width in pixels.
    pub w: f32,
    /// Height in pixels.
    pub h: f32,
}

impl RectF {
    /// Creates a new rectangle.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Returns `true` if `(px, py)` lies inside this rectangle.
    #[must_use]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Action triggered when the user clicks an interactive canvas element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HitAction {
    /// Jump directly to a block from the TOC sidebar.
    JumpToBlock(usize),
    /// Copy a fenced code block's raw code body to the clipboard.
    CopyCodeBlock(usize),
    /// Select/focus a document block for `y` / `Ctrl+C` clipboard yanking.
    SelectBlock(usize),
    /// Jump proportionally along the scrollbar (`0.0..=1.0`).
    ScrollbarFraction(f32),
}

/// Interactive region recorded during frame painting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitRegion {
    /// Bounding box in physical pixels.
    pub rect: RectF,
    /// Action produced when clicked.
    pub action: HitAction,
}

/// Layout metadata and hit-test map returned by [`crate::CpuLayoutEngine::render_frame`].
#[derive(Debug, Clone)]
pub struct FrameLayout {
    /// All interactive regions in this frame.
    pub hits: Vec<HitRegion>,
    /// Scrollbar track bounds for pointer drag scrubbing.
    pub scrollbar_track: Option<RectF>,
    /// TOC sidebar bounds for routing mouse wheel scrolling.
    pub toc_rect: Option<RectF>,
    /// `true` only when the TOC has more rows than fit in `toc_rect`.
    pub toc_overflows: bool,
    /// Total document height in physical pixels.
    pub total_doc_height: f32,
    /// Maximum clamped scroll offset in physical pixels (`(total_doc_height - viewport_h).max(0)`).
    pub max_scroll_y: f32,
    /// Range of document block indices rendered in this frame.
    pub visible_blocks: Range<usize>,
    /// Current number of cached shaped blocks.
    pub cache_len: usize,
    /// Maximum capacity of the bounded LRU shaping cache.
    pub cache_cap: usize,
}

impl FrameLayout {
    /// Resolves the highest-priority [`HitAction`] at `(x, y)`.
    #[must_use]
    pub fn hit_test(&self, x: f32, y: f32) -> Option<HitAction> {
        if let Some(track) = self.scrollbar_track
            && track.contains(x, y)
            && track.h > 0.0
        {
            let frac = ((y - track.y) / track.h).clamp(0.0, 1.0);
            return Some(HitAction::ScrollbarFraction(frac));
        }

        for region in &self.hits {
            if matches!(
                region.action,
                HitAction::CopyCodeBlock(_) | HitAction::JumpToBlock(_)
            ) && region.rect.contains(x, y)
            {
                return Some(region.action);
            }
        }

        for region in &self.hits {
            if matches!(region.action, HitAction::SelectBlock(_)) && region.rect.contains(x, y) {
                return Some(region.action);
            }
        }

        None
    }

    /// Computes a clamped `0.0..=1.0` scrollbar fraction for pointer Y during dragging.
    #[must_use]
    pub fn scrollbar_fraction_for_y(&self, y: f32) -> Option<f32> {
        let track = self.scrollbar_track?;
        if track.h <= 0.0 {
            return None;
        }
        Some(((y - track.y) / track.h).clamp(0.0, 1.0))
    }
}
