//! Canonical viewer state with smooth pixel scrolling + block-anchor preservation.

use marktiny_core::{BreezePalette, SearchHit, ViewerConfig};

/// Maximum document byte length (`1 MiB`) for live incremental search on every keystroke.
pub const INSTANT_SEARCH_MAX_BYTES: usize = 1024 * 1024;

/// Semantic block-anchored scroll position used across zoom/resize/reload and TOC jumps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollAnchor {
    /// Top-most visible block index in [`marktiny_core::DocumentIndex`].
    pub block_index: usize,
    /// Vertical pixel offset into `block_index` scrolled past the top of the viewport (`>= 0.0`).
    pub offset_in_block_px: f32,
}

impl Default for ScrollAnchor {
    fn default() -> Self {
        Self {
            block_index: 0,
            offset_in_block_px: 0.0,
        }
    }
}

/// Complete mutable viewer state rendered by [`crate::CpuLayoutEngine`].
#[derive(Debug, Clone)]
pub struct ViewerState {
    /// Semantic anchor kept synchronized with `scroll_y` so zoom/resize/reload preserve reading spot.
    pub anchor: ScrollAnchor,
    /// Current rendered vertical scroll position in physical pixels.
    pub scroll_y: f32,
    /// Target vertical scroll position for silky 60/120Hz exponential interpolation.
    pub target_scroll_y: f32,
    /// Pending direct block jump (`Some(idx)`) resolved with 0-pixel error on next layout pass.
    pub pending_jump_block: Option<usize>,
    /// Zoom percentage (`60..=220`, default `100`).
    pub zoom_pct: u16,
    /// Whether the virtualized TOC sidebar is visible.
    pub show_toc: bool,
    /// Top visible row index inside the virtualized TOC sidebar.
    pub toc_scroll_row: usize,
    /// Whether the TOC sidebar auto-follows the active heading.
    pub toc_follow_active: bool,
    /// Currently focused/selected block index for `y` / `Ctrl+C` clipboard yanking.
    pub selected_block: Option<usize>,
    /// Whether the top search bar is open.
    pub search_open: bool,
    /// Active search query string.
    pub search_query: String,
    /// `true` on large (`> 1 MiB`) documents when query changed and awaits `Enter`.
    pub search_pending_enter: bool,
    /// Block-level search matches for the current executed query.
    pub search_hits: Vec<SearchHit>,
    /// Current index within `search_hits`.
    pub active_hit: Option<usize>,
    /// Short document title or filename shown in the status bar.
    pub doc_title: String,
    /// Transient user feedback toast.
    pub status_toast: Option<String>,
    /// Active KDE Breeze color palette.
    pub palette: BreezePalette,
    /// Loaded typography configuration (`~/.config/marktiny/config.ini`).
    pub config: ViewerConfig,
    /// `true` when running as a floating KDE KWin Wayland QuickLook overlay (`zwlr_layer_shell_v1`).
    pub quicklook_mode: bool,
}

impl ViewerState {
    /// Creates a new [`ViewerState`] for a document with `doc_title`.
    #[must_use]
    pub fn new(
        doc_title: impl Into<String>,
        palette: BreezePalette,
        config: ViewerConfig,
        has_toc: bool,
    ) -> Self {
        Self {
            anchor: ScrollAnchor::default(),
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            pending_jump_block: None,
            zoom_pct: 100,
            show_toc: has_toc,
            toc_scroll_row: 0,
            toc_follow_active: true,
            selected_block: None,
            search_open: false,
            search_query: String::new(),
            search_pending_enter: false,
            search_hits: Vec::new(),
            active_hit: None,
            doc_title: doc_title.into(),
            status_toast: None,
            palette,
            config,
            quicklook_mode: false,
        }
    }

    /// Jumps directly to `block_index` with 0-pixel vertical drift.
    pub fn jump_to_block(&mut self, block_index: usize, block_count: usize) {
        if block_count == 0 {
            self.anchor = ScrollAnchor::default();
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.pending_jump_block = None;
            return;
        }
        let target = block_index.min(block_count - 1);
        self.anchor = ScrollAnchor {
            block_index: target,
            offset_in_block_px: 0.0,
        };
        self.pending_jump_block = Some(target);
        self.toc_follow_active = true;
    }

    /// Adds a smooth scroll delta (`delta_px > 0` scrolls down) clamped to `0.0..=max_scroll_y`.
    pub fn add_smooth_scroll_delta(&mut self, delta_px: f32, max_scroll_y: f32) {
        self.pending_jump_block = None;
        let max_y = max_scroll_y.max(0.0);
        self.target_scroll_y = (self.target_scroll_y + delta_px).clamp(0.0, max_y);
        self.toc_follow_active = true;
    }

    /// Jumps immediately without inertia (used for scrollbar drag scrubbing).
    pub fn set_scroll_immediate(&mut self, y: f32, max_scroll_y: f32) {
        self.pending_jump_block = None;
        let clamped = y.clamp(0.0, max_scroll_y.max(0.0));
        self.scroll_y = clamped;
        self.target_scroll_y = clamped;
        self.toc_follow_active = true;
    }

    /// Advances smooth exponential scroll interpolation by `dt_secs`.
    ///
    /// Returns `true` if another animation frame is needed, or `false` once settled (0% idle CPU).
    pub fn step_smooth_scroll(&mut self, dt_secs: f32) -> bool {
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() <= 0.5 {
            self.scroll_y = self.target_scroll_y;
            return false;
        }
        let dt = dt_secs.clamp(0.002, 0.05);
        let alpha = 1.0 - (-22.0 * dt).exp();
        self.scroll_y += diff * alpha;
        (self.target_scroll_y - self.scroll_y).abs() > 0.5
    }

    /// Returns `true` while smooth scroll animation is still approaching `target_scroll_y`.
    #[must_use]
    pub fn is_animating_scroll(&self) -> bool {
        (self.target_scroll_y - self.scroll_y).abs() > 0.5
    }

    /// Clamps anchor after a document reload while preserving `block_index`.
    pub fn clamp_anchor(&mut self, block_count: usize) {
        if block_count == 0 {
            self.anchor = ScrollAnchor::default();
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            self.pending_jump_block = None;
            self.selected_block = None;
            return;
        }
        if self.anchor.block_index >= block_count {
            self.anchor.block_index = block_count - 1;
            self.anchor.offset_in_block_px = 0.0;
        }
        if self.anchor.offset_in_block_px < 0.0 || !self.anchor.offset_in_block_px.is_finite() {
            self.anchor.offset_in_block_px = 0.0;
        }
        if let Some(sel) = self.selected_block
            && sel >= block_count
        {
            self.selected_block = None;
        }
    }

    /// Increases zoom by 10% (capped at 220%), preserving [`ScrollAnchor::block_index`].
    pub fn zoom_in(&mut self) {
        self.zoom_pct = (self.zoom_pct + 10).min(220);
        self.pending_jump_block = Some(self.anchor.block_index);
    }

    /// Decreases zoom by 10% (floored at 60%), preserving [`ScrollAnchor::block_index`].
    pub fn zoom_out(&mut self) {
        self.zoom_pct = self.zoom_pct.saturating_sub(10).max(60);
        self.pending_jump_block = Some(self.anchor.block_index);
    }

    /// Resets zoom to 100%, preserving [`ScrollAnchor::block_index`].
    pub fn zoom_reset(&mut self) {
        self.zoom_pct = 100;
        self.pending_jump_block = Some(self.anchor.block_index);
    }

    /// Returns the active zoom scale multiplier (`1.0` at 100%).
    #[must_use]
    pub fn zoom_scale(&self) -> f32 {
        f32::from(self.zoom_pct) / 100.0
    }

    /// Returns the active search query only when highlights should be painted.
    #[must_use]
    pub fn active_highlight_query(&self) -> Option<&str> {
        if self.search_pending_enter {
            return None;
        }
        let q = self.search_query.trim();
        if q.is_empty() { None } else { Some(q) }
    }
}
