//! `CpuLayoutEngine` with unified pixel-height table (`ScrollMetrics`), rock-steady scrollbar,
//! exact bottom-of-document clamping, bounded LRU `cosmic-text` shaping, and headless PNG export.

use std::path::Path;

use cosmic_text::{
    Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use marktiny_core::{BlockEntry, BreezePalette, ChunkKind, DocumentIndex, Rgb, active_toc_index};
use tiny_skia::Pixmap;

use crate::cache::{BlockCacheKey, BlockChrome, DEFAULT_BLOCK_CACHE_CAP, ShapedBlockCache};
use crate::error::LayoutError;
use crate::hit::{FrameLayout, HitAction, HitRegion, RectF};
use crate::paint::{
    draw_line, draw_shaped_buffer, draw_task_checkbox, fill_rect, fill_rounded_rect,
    stroke_rounded_rect,
};
use crate::state::{ScrollAnchor, ViewerState};

/// Documents with up to this many blocks are eagerly pre-measured once on layout change (<4 ms)
/// so scrollbar height and bottom bounds are 100% pixel-exact from frame #1.
const EAGER_MEASURE_MAX_BLOCKS: usize = 256;

#[derive(Debug, Default)]
struct ScrollMetrics {
    block_count: usize,
    col_w_px: u32,
    table_w_px: u32,
    zoom_pct: u16,
    scale_bits: u32,
    block_heights: Vec<f32>,
    prefix_y: Vec<f32>,
    prefix_dirty: bool,
}

impl ScrollMetrics {
    fn invalidate(&mut self) {
        self.block_count = 0;
        self.col_w_px = 0;
        self.table_w_px = 0;
        self.block_heights.clear();
        self.prefix_y.clear();
        self.prefix_dirty = false;
    }

    fn matches(
        &self,
        block_count: usize,
        col_w_px: u32,
        table_w_px: u32,
        zoom_pct: u16,
        doc_scale: f32,
    ) -> bool {
        self.block_count == block_count
            && self.col_w_px == col_w_px
            && self.table_w_px == table_w_px
            && self.zoom_pct == zoom_pct
            && self.scale_bits == doc_scale.to_bits()
    }

    fn rebuild_prefix(&mut self) {
        self.prefix_y.clear();
        self.prefix_y.reserve(self.block_heights.len() + 1);
        let mut acc = 0.0f32;
        self.prefix_y.push(0.0);
        for &h in &self.block_heights {
            acc += h;
            self.prefix_y.push(acc);
        }
        self.prefix_dirty = false;
    }

    fn total_blocks_height(&self) -> f32 {
        self.prefix_y.last().copied().unwrap_or(0.0)
    }

    fn block_top(&self, idx: usize) -> f32 {
        self.prefix_y.get(idx).copied().unwrap_or(0.0)
    }

    fn block_at_y(&self, y: f32) -> usize {
        if self.prefix_y.len() <= 1 || y <= 0.0 {
            return 0;
        }
        let pos = self.prefix_y.partition_point(|&py| py <= y);
        pos.saturating_sub(1)
            .min(self.block_heights.len().saturating_sub(1))
    }

    fn update_height(&mut self, idx: usize, measured_h: f32) {
        if let Some(slot) = self.block_heights.get_mut(idx)
            && (measured_h - *slot).abs() > 0.5
        {
            *slot = measured_h;
            self.prefix_dirty = true;
        }
    }
}

/// Pure-Rust CPU vector & typography engine (0 GPU contexts, 0 `unsafe`).
pub struct CpuLayoutEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
    block_cache: ShapedBlockCache,
    ui_label_buffer: Buffer,
    metrics: ScrollMetrics,
}

impl std::fmt::Debug for CpuLayoutEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpuLayoutEngine")
            .field("cached_blocks", &self.block_cache.len())
            .finish_non_exhaustive()
    }
}

impl Default for CpuLayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuLayoutEngine {
    /// Initializes `FontSystem`, `SwashCache`, and 96-block LRU cache.
    #[must_use]
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();
        let ui_label_buffer = Buffer::new(&mut font_system, Metrics::new(13.0, 18.0));
        Self {
            font_system,
            swash_cache: SwashCache::new(),
            block_cache: ShapedBlockCache::with_capacity(DEFAULT_BLOCK_CACHE_CAP),
            ui_label_buffer,
            metrics: ScrollMetrics::default(),
        }
    }

    /// Clears the shaped-block LRU cache and height table (e.g. after full reload).
    pub fn clear_cache(&mut self) {
        self.block_cache.clear();
        self.metrics.invalidate();
    }

    /// Incrementally invalidates only `changed_blocks` after the file changed on disk.
    pub fn invalidate_blocks(&mut self, changed_blocks: &[u32]) {
        if changed_blocks.is_empty() {
            return;
        }
        self.block_cache.invalidate_blocks(changed_blocks);
        self.metrics.invalidate();
    }

    /// Adds a smooth pixel scroll delta clamped against the current document height.
    pub fn scroll_by_pixels(
        &mut self,
        index: &DocumentIndex,
        state: &mut ViewerState,
        delta_px: f32,
        viewport_width_px: u32,
        viewport_height_px: u32,
        scale_factor: f32,
    ) {
        if index.is_empty() || delta_px.abs() < 0.1 {
            return;
        }
        let ui_scale = scale_factor.max(0.75);
        let doc_scale = ui_scale * state.zoom_scale();
        let (col_w, table_w) =
            self.compute_layout_widths(viewport_width_px, index, state, scale_factor);
        self.ensure_scroll_metrics(index, state, col_w, table_w, doc_scale);

        let body_h = self.compute_body_height(viewport_height_px, state, ui_scale);
        let max_scroll = self.compute_max_scroll_y(body_h, ui_scale);
        state.add_smooth_scroll_delta(delta_px, max_scroll);
    }

    /// Maps a `0.0..=1.0` scrollbar fraction directly to pixel `scroll_y` without rubber-banding.
    pub fn scroll_to_fraction(
        &mut self,
        index: &DocumentIndex,
        state: &mut ViewerState,
        fraction: f32,
        viewport_width_px: u32,
        viewport_height_px: u32,
        scale_factor: f32,
    ) {
        if index.is_empty() {
            state.set_scroll_immediate(0.0, 0.0);
            return;
        }
        let ui_scale = scale_factor.max(0.75);
        let doc_scale = ui_scale * state.zoom_scale();
        let (col_w, table_w) =
            self.compute_layout_widths(viewport_width_px, index, state, scale_factor);
        self.ensure_scroll_metrics(index, state, col_w, table_w, doc_scale);

        let body_h = self.compute_body_height(viewport_height_px, state, ui_scale);
        let max_scroll = self.compute_max_scroll_y(body_h, ui_scale);
        state.set_scroll_immediate(fraction.clamp(0.0, 1.0) * max_scroll, max_scroll);
    }

    /// Renders a complete frame into `pixmap` and returns interactive [`FrameLayout`] regions.
    pub fn render_frame(
        &mut self,
        pixmap: &mut Pixmap,
        index: &DocumentIndex,
        state: &mut ViewerState,
        scale_factor: f32,
    ) -> Result<FrameLayout, LayoutError> {
        let width_px = pixmap.width();
        let height_px = pixmap.height();
        if width_px == 0 || height_px == 0 {
            return Err(LayoutError::InvalidViewport {
                width: width_px,
                height: height_px,
            });
        }

        let wf = width_px as f32;
        let hf = height_px as f32;
        let ui_scale = scale_factor.max(0.75);
        let doc_scale = ui_scale * state.zoom_scale();
        let palette = state.palette;

        fill_rect(
            pixmap,
            RectF::new(0.0, 0.0, wf, hf),
            palette.bg_canvas,
            255,
            None,
        );

        let quicklook_bar_h = if state.quicklook_mode {
            (32.0 * ui_scale).round()
        } else {
            0.0
        };
        let search_bar_h = if state.search_open {
            (36.0 * ui_scale).round()
        } else {
            0.0
        };
        let top_bar_h = quicklook_bar_h + search_bar_h;
        let status_bar_h = (28.0 * ui_scale).round();
        let body_top = top_bar_h;
        let body_h = (hf - top_bar_h - status_bar_h).max(1.0);

        let show_toc = state.show_toc && !index.toc().is_empty() && wf >= 560.0 * ui_scale;
        let toc_w = if show_toc {
            (250.0 * ui_scale).round().min(wf * 0.35)
        } else {
            0.0
        };
        let scrollbar_w = (12.0 * ui_scale).round();

        let doc_area_x = toc_w;
        let doc_area_w = (wf - toc_w - scrollbar_w).max(80.0);
        let doc_clip = RectF::new(doc_area_x, body_top, doc_area_w, body_h);

        let margin_x = (32.0 * ui_scale).round();
        let table_margin_x = (16.0 * ui_scale).round().min(margin_x);
        let avail_w = (doc_clip.w - margin_x * 2.0).max(120.0);
        let max_col_w = (state.config.max_width * doc_scale).max(240.0);
        let col_w = avail_w.min(max_col_w).round();
        let table_max_w = (doc_clip.w - table_margin_x * 2.0).max(col_w).round();
        let col_w_u32 = col_w as u32;
        let table_w_u32 = table_max_w as u32;

        // Ensure pixel-accurate height table before computing scroll clamping & TOC highlight.
        let prev_block = state.anchor.block_index;
        let metrics_changed = !self.metrics.matches(
            index.block_count(),
            col_w_u32,
            table_w_u32,
            state.zoom_pct,
            doc_scale,
        );
        self.ensure_scroll_metrics(index, state, col_w_u32, table_w_u32, doc_scale);
        if self.metrics.prefix_dirty {
            self.metrics.rebuild_prefix();
        }

        let max_scroll_y = self.compute_max_scroll_y(body_h, ui_scale);

        // Resolve direct jumps (TOC click, search hit, zoom/resize anchor preservation).
        if let Some(target_idx) = state.pending_jump_block.take() {
            let y = self.metrics.block_top(target_idx).clamp(0.0, max_scroll_y);
            state.scroll_y = y;
            state.target_scroll_y = y;
        } else if metrics_changed && prev_block > 0 && !index.is_empty() {
            let y = self
                .metrics
                .block_top(prev_block.min(index.block_count() - 1))
                .clamp(0.0, max_scroll_y);
            state.scroll_y = y;
            state.target_scroll_y = y;
        } else {
            state.scroll_y = state.scroll_y.clamp(0.0, max_scroll_y);
            state.target_scroll_y = state.target_scroll_y.clamp(0.0, max_scroll_y);
        }

        // Sync semantic ScrollAnchor from continuous pixel scroll_y.
        if !index.is_empty() {
            let top_idx = self.metrics.block_at_y(state.scroll_y);
            let top_y = self.metrics.block_top(top_idx);
            state.anchor = ScrollAnchor {
                block_index: top_idx,
                offset_in_block_px: (state.scroll_y - top_y).max(0.0),
            };
        }
        state.clamp_anchor(index.block_count());

        let mut hits = Vec::new();

        // 1. Virtualized TOC left sidebar (tracks toc_overflows)
        let (toc_rect, toc_overflows) = if show_toc {
            let rect = RectF::new(0.0, body_top, toc_w, body_h);
            let overflows = self.paint_toc_sidebar(pixmap, index, state, rect, ui_scale, &mut hits);
            (Some(rect), overflows)
        } else {
            (None, false)
        };

        // 2. Virtualized Document Viewport rendered strictly from continuous `state.scroll_y`
        let visible_blocks = self.paint_document_viewport(
            pixmap,
            index,
            state,
            doc_clip,
            col_w,
            table_max_w,
            margin_x,
            table_margin_x,
            ui_scale,
            doc_scale,
            &mut hits,
        );

        // Rebuild prefix table if any newly shaped block refined its heuristic height.
        if self.metrics.prefix_dirty {
            self.metrics.rebuild_prefix();
        }
        let final_total_h = self.total_doc_height(ui_scale);
        let final_max_scroll = self.compute_max_scroll_y(body_h, ui_scale);

        // 3. Rock-steady Scrollbar Track & Thumb
        let scrollbar_track = if !index.is_empty() {
            let track = RectF::new(wf - scrollbar_w, body_top, scrollbar_w, body_h);
            paint_scrollbar(
                pixmap,
                track,
                body_h,
                final_total_h,
                state.scroll_y,
                final_max_scroll,
                &palette,
                ui_scale,
            );
            Some(track)
        } else {
            None
        };

        if state.quicklook_mode {
            let ql_rect = RectF::new(0.0, 0.0, wf, quicklook_bar_h);
            self.paint_quicklook_header(pixmap, state, ql_rect, ui_scale);
        }

        if state.search_open {
            let search_rect = RectF::new(0.0, quicklook_bar_h, wf, search_bar_h);
            self.paint_search_bar(pixmap, index, state, search_rect, ui_scale);
        }

        let status_rect = RectF::new(0.0, hf - status_bar_h, wf, status_bar_h);
        self.paint_status_bar(pixmap, index, state, status_rect, ui_scale);

        // In QuickLook floating overlay mode, frame the surface with a crisp Breeze accent border.
        if state.quicklook_mode {
            let bw = (2.0 * ui_scale).max(2.0);
            fill_rect(
                pixmap,
                RectF::new(0.0, 0.0, wf, bw),
                palette.accent,
                235,
                None,
            );
            fill_rect(
                pixmap,
                RectF::new(0.0, hf - bw, wf, bw),
                palette.accent,
                235,
                None,
            );
            fill_rect(
                pixmap,
                RectF::new(0.0, 0.0, bw, hf),
                palette.accent,
                235,
                None,
            );
            fill_rect(
                pixmap,
                RectF::new(wf - bw, 0.0, bw, hf),
                palette.accent,
                235,
                None,
            );
        }

        Ok(FrameLayout {
            hits,
            scrollbar_track,
            toc_rect,
            toc_overflows,
            total_doc_height: final_total_h,
            max_scroll_y: final_max_scroll,
            visible_blocks,
            cache_len: self.block_cache.len(),
            cache_cap: self.block_cache.capacity(),
        })
    }

    /// Renders a single frame headlessly and writes a `.png` file to `out_path`.
    pub fn render_to_png(
        &mut self,
        index: &DocumentIndex,
        state: &mut ViewerState,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
        out_path: &Path,
    ) -> Result<FrameLayout, LayoutError> {
        if width_px == 0 || height_px == 0 {
            return Err(LayoutError::InvalidViewport {
                width: width_px,
                height: height_px,
            });
        }
        let mut pixmap = Pixmap::new(width_px, height_px).ok_or(LayoutError::PixmapAllocation {
            width: width_px,
            height: height_px,
        })?;
        let layout = self.render_frame(&mut pixmap, index, state, scale_factor)?;
        pixmap
            .save_png(out_path)
            .map_err(|err| LayoutError::PngExport {
                path: out_path.to_path_buf(),
                reason: err.to_string(),
            })?;
        Ok(layout)
    }

    fn compute_body_height(
        &self,
        viewport_height_px: u32,
        state: &ViewerState,
        ui_scale: f32,
    ) -> f32 {
        let ql_h = if state.quicklook_mode {
            (32.0 * ui_scale).round()
        } else {
            0.0
        };
        let search_h = if state.search_open {
            (36.0 * ui_scale).round()
        } else {
            0.0
        };
        let status_bar_h = (28.0 * ui_scale).round();
        (viewport_height_px as f32 - ql_h - search_h - status_bar_h).max(1.0)
    }

    fn total_doc_height(&self, ui_scale: f32) -> f32 {
        let top_pad = 20.0 * ui_scale;
        let bottom_pad = 48.0 * ui_scale;
        self.metrics.total_blocks_height() + top_pad + bottom_pad
    }

    fn compute_max_scroll_y(&self, body_h: f32, ui_scale: f32) -> f32 {
        (self.total_doc_height(ui_scale) - body_h).max(0.0)
    }

    fn compute_layout_widths(
        &self,
        viewport_width_px: u32,
        index: &DocumentIndex,
        state: &ViewerState,
        scale_factor: f32,
    ) -> (u32, u32) {
        let wf = viewport_width_px as f32;
        let ui_scale = scale_factor.max(0.75);
        let doc_scale = ui_scale * state.zoom_scale();
        let show_toc = state.show_toc && !index.toc().is_empty() && wf >= 560.0 * ui_scale;
        let toc_w = if show_toc {
            (250.0 * ui_scale).round().min(wf * 0.35)
        } else {
            0.0
        };
        let scrollbar_w = (12.0 * ui_scale).round();
        let doc_area_w = (wf - toc_w - scrollbar_w).max(80.0);
        let margin_x = (32.0 * ui_scale).round();
        let table_margin_x = (16.0 * ui_scale).round().min(margin_x);
        let avail = (doc_area_w - margin_x * 2.0).max(120.0);
        let max_w = (state.config.max_width * doc_scale).max(240.0);
        let col_w = avail.min(max_w).round();
        let table_w = (doc_area_w - table_margin_x * 2.0).max(col_w).round();
        (col_w as u32, table_w as u32)
    }

    fn ensure_scroll_metrics(
        &mut self,
        index: &DocumentIndex,
        state: &ViewerState,
        col_w_px: u32,
        table_w_px: u32,
        doc_scale: f32,
    ) {
        let count = index.block_count();
        if self
            .metrics
            .matches(count, col_w_px, table_w_px, state.zoom_pct, doc_scale)
        {
            return;
        }

        self.metrics.block_count = count;
        self.metrics.col_w_px = col_w_px;
        self.metrics.table_w_px = table_w_px;
        self.metrics.zoom_pct = state.zoom_pct;
        self.metrics.scale_bits = doc_scale.to_bits();
        self.metrics.block_heights.clear();
        self.metrics.block_heights.reserve(count);

        if count <= EAGER_MEASURE_MAX_BLOCKS {
            // Eagerly measure every block height once (<4 ms for typical docs):
            // scrollbar size and bottom clamping are 100% exact from frame #1!
            for block_idx in 0..count {
                let is_table = index
                    .blocks()
                    .get(block_idx)
                    .is_some_and(|b| matches!(b.kind, ChunkKind::Table));
                let key = BlockCacheKey {
                    block_index: block_idx,
                    width_px: if is_table { table_w_px } else { col_w_px },
                    zoom_pct: state.zoom_pct,
                    is_dark: state.palette.is_dark,
                };
                let h = self
                    .block_cache
                    .get_or_shape_mut(
                        &mut self.font_system,
                        index,
                        key,
                        &state.palette,
                        &state.config,
                        doc_scale,
                    )
                    .map_or(28.0 * doc_scale, |b| b.total_height);
                self.metrics.block_heights.push(h);
            }
        } else {
            let chars_per_line = ((col_w_px as f32) / (8.0 * doc_scale)).max(24.0);
            for entry in index.blocks() {
                self.metrics.block_heights.push(estimate_block_height(
                    entry,
                    chars_per_line,
                    doc_scale,
                ));
            }
        }
        self.metrics.rebuild_prefix();
    }

    fn paint_toc_sidebar(
        &mut self,
        pixmap: &mut Pixmap,
        index: &DocumentIndex,
        state: &mut ViewerState,
        rect: RectF,
        ui_scale: f32,
        hits: &mut Vec<HitRegion>,
    ) -> bool {
        let palette = state.palette;
        fill_rect(pixmap, rect, palette.bg_chrome, 255, None);
        draw_line(
            pixmap,
            rect.x + rect.w - 1.0,
            rect.y,
            rect.x + rect.w - 1.0,
            rect.y + rect.h,
            1.0,
            palette.border,
            255,
        );

        let header_h = (32.0 * ui_scale).round();
        self.draw_ui_label(
            pixmap,
            "CONTENTS",
            rect.x + 14.0 * ui_scale,
            rect.y + 8.0 * ui_scale,
            rect.w - 24.0 * ui_scale,
            11.5 * ui_scale,
            palette.accent,
            true,
            false,
            rect,
        );
        draw_line(
            pixmap,
            rect.x + 10.0 * ui_scale,
            rect.y + header_h,
            rect.x + rect.w - 10.0 * ui_scale,
            rect.y + header_h,
            1.0,
            palette.border,
            180,
        );

        let toc = index.toc();
        if toc.is_empty() {
            return false;
        }

        let row_h = (24.0 * ui_scale).round().max(16.0);
        let list_top = rect.y + header_h + 4.0 * ui_scale;
        let list_h = (rect.h - header_h - 8.0 * ui_scale).max(row_h);
        let visible_rows = ((list_h / row_h).floor() as usize).max(1);
        let overflows = toc.len() > visible_rows;
        let active_idx = active_toc_index(toc, state.anchor.block_index);

        if state.toc_follow_active
            && let Some(act) = active_idx
        {
            if act < state.toc_scroll_row {
                state.toc_scroll_row = act;
            } else if act >= state.toc_scroll_row + visible_rows {
                state.toc_scroll_row = act + 1 - visible_rows;
            }
        }
        let max_scroll = toc.len().saturating_sub(visible_rows);
        state.toc_scroll_row = state.toc_scroll_row.min(max_scroll);

        let end_row = (state.toc_scroll_row + visible_rows + 1).min(toc.len());
        let list_clip = RectF::new(rect.x, list_top, rect.w - 2.0, list_h);

        for (row_offset, toc_idx) in (state.toc_scroll_row..end_row).enumerate() {
            let Some(item) = toc.get(toc_idx) else {
                continue;
            };
            let ry = list_top + (row_offset as f32) * row_h;
            let row_rect = RectF::new(
                rect.x + 4.0 * ui_scale,
                ry,
                rect.w - 10.0 * ui_scale,
                row_h - 1.0,
            );
            let is_active = active_idx == Some(toc_idx);

            if is_active {
                fill_rounded_rect(pixmap, row_rect, 4.0 * ui_scale, palette.accent, 42);
                fill_rect(
                    pixmap,
                    RectF::new(
                        row_rect.x,
                        row_rect.y + 3.0 * ui_scale,
                        3.0 * ui_scale,
                        (row_rect.h - 6.0 * ui_scale).max(4.0),
                    ),
                    palette.accent,
                    255,
                    Some(list_clip),
                );
            }

            let indent = f32::from(item.level.saturating_sub(1).min(4)) * (11.0 * ui_scale);
            let fg = if is_active {
                palette.accent
            } else if item.level == 1 {
                palette.fg_primary
            } else {
                palette.fg_muted
            };
            self.draw_ui_label(
                pixmap,
                &item.title,
                row_rect.x + 10.0 * ui_scale + indent,
                ry + 3.0 * ui_scale,
                (row_rect.w - 14.0 * ui_scale - indent).max(24.0),
                12.5 * ui_scale,
                fg,
                is_active || item.level == 1,
                false,
                list_clip,
            );

            hits.push(HitRegion {
                rect: row_rect,
                action: HitAction::JumpToBlock(item.block_index),
            });
        }
        overflows
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_document_viewport(
        &mut self,
        pixmap: &mut Pixmap,
        index: &DocumentIndex,
        state: &ViewerState,
        doc_clip: RectF,
        col_w: f32,
        table_max_w: f32,
        margin_x: f32,
        table_margin_x: f32,
        ui_scale: f32,
        doc_scale: f32,
        hits: &mut Vec<HitRegion>,
    ) -> std::ops::Range<usize> {
        let palette = state.palette;
        if index.is_empty() {
            self.draw_ui_label(
                pixmap,
                "Empty Markdown document. Pass a file path to marktiny-gui.",
                doc_clip.x + 32.0 * ui_scale,
                doc_clip.y + 32.0 * ui_scale,
                doc_clip.w - 64.0 * ui_scale,
                15.0 * ui_scale,
                palette.fg_muted,
                false,
                false,
                doc_clip,
            );
            return 0..0;
        }

        let col_w_u32 = col_w as u32;
        let table_w_u32 = table_max_w as u32;
        let col_x = doc_clip.x + ((doc_clip.w - col_w) * 0.5).max(margin_x);
        let top_pad = 20.0 * ui_scale;

        let start_idx = self.metrics.block_at_y(state.scroll_y);
        let mut cursor_y =
            doc_clip.y + top_pad + self.metrics.block_top(start_idx) - state.scroll_y;
        let mut end_idx = start_idx;

        let active_match_block = state
            .active_hit
            .and_then(|i| state.search_hits.get(i))
            .map(|h| h.block_index);
        let highlight_query = state.active_highlight_query();

        for block_idx in start_idx..index.block_count() {
            if cursor_y > doc_clip.y + doc_clip.h {
                break;
            }
            end_idx = block_idx + 1;

            let is_table = index
                .blocks()
                .get(block_idx)
                .is_some_and(|b| matches!(b.kind, ChunkKind::Table));
            let key = BlockCacheKey {
                block_index: block_idx,
                width_px: if is_table { table_w_u32 } else { col_w_u32 },
                zoom_pct: state.zoom_pct,
                is_dark: palette.is_dark,
            };
            let Some(shaped) = self.block_cache.get_or_shape_mut(
                &mut self.font_system,
                index,
                key,
                &palette,
                &state.config,
                doc_scale,
            ) else {
                continue;
            };

            let block_h = shaped.total_height;
            self.metrics.update_height(block_idx, block_h);

            let block_bottom = cursor_y + block_h;
            if block_bottom >= doc_clip.y {
                let is_selected = state.selected_block == Some(block_idx);
                let is_active_hit = active_match_block == Some(block_idx);
                let (block_x, block_w) = match &shaped.chrome {
                    BlockChrome::TableGrid { table_w, .. } if *table_w > col_w + 0.5 => (
                        doc_clip.x + ((doc_clip.w - *table_w) * 0.5).max(table_margin_x),
                        *table_w,
                    ),
                    BlockChrome::TableGrid { table_w, .. } => (col_x, *table_w),
                    _ => (col_x, col_w),
                };

                if is_selected || is_active_hit {
                    let marker_rgb = if is_active_hit {
                        palette.alert_warning
                    } else {
                        palette.accent
                    };
                    fill_rect(
                        pixmap,
                        RectF::new(
                            (block_x - 10.0 * ui_scale).max(doc_clip.x + 2.0),
                            cursor_y,
                            3.0 * ui_scale,
                            (block_h - 10.0 * doc_scale).max(8.0),
                        ),
                        marker_rgb,
                        210,
                        Some(doc_clip),
                    );
                }

                match &shaped.chrome {
                    BlockChrome::None => {}
                    BlockChrome::HeadingRule { rule_y } => {
                        let y = cursor_y + *rule_y;
                        if y >= doc_clip.y && y <= doc_clip.y + doc_clip.h {
                            draw_line(pixmap, col_x, y, col_x + col_w, y, 1.0, palette.border, 200);
                        }
                    }
                    BlockChrome::CodeCard {
                        card_h,
                        header_h,
                        copy_btn,
                    } => {
                        let card_rect = RectF::new(col_x, cursor_y, col_w, *card_h);
                        fill_rect(pixmap, card_rect, palette.bg_code, 255, Some(doc_clip));
                        fill_rect(
                            pixmap,
                            RectF::new(col_x, cursor_y, col_w, *header_h),
                            palette.bg_chrome,
                            255,
                            Some(doc_clip),
                        );
                        let hdr_y = cursor_y + *header_h;
                        if hdr_y >= doc_clip.y && hdr_y <= doc_clip.y + doc_clip.h {
                            draw_line(
                                pixmap,
                                col_x,
                                hdr_y,
                                col_x + col_w,
                                hdr_y,
                                1.0,
                                palette.border,
                                200,
                            );
                        }
                        fill_rect(
                            pixmap,
                            RectF::new(col_x, cursor_y, col_w, 1.0),
                            palette.border,
                            220,
                            Some(doc_clip),
                        );
                        fill_rect(
                            pixmap,
                            RectF::new(col_x, cursor_y + *card_h - 1.0, col_w, 1.0),
                            palette.border,
                            220,
                            Some(doc_clip),
                        );
                        fill_rect(
                            pixmap,
                            RectF::new(col_x, cursor_y, 1.0, *card_h),
                            palette.border,
                            220,
                            Some(doc_clip),
                        );
                        fill_rect(
                            pixmap,
                            RectF::new(col_x + col_w - 1.0, cursor_y, 1.0, *card_h),
                            palette.border,
                            220,
                            Some(doc_clip),
                        );

                        let btn_rect = RectF::new(
                            col_x + copy_btn.0,
                            cursor_y + copy_btn.1,
                            copy_btn.2,
                            copy_btn.3,
                        );
                        if btn_rect.y >= doc_clip.y
                            && btn_rect.y + btn_rect.h <= doc_clip.y + doc_clip.h
                        {
                            fill_rounded_rect(
                                pixmap,
                                btn_rect,
                                4.0 * doc_scale,
                                palette.accent,
                                38,
                            );
                            stroke_rounded_rect(
                                pixmap,
                                btn_rect,
                                4.0 * doc_scale,
                                1.0,
                                palette.accent,
                                190,
                            );
                            hits.push(HitRegion {
                                rect: btn_rect,
                                action: HitAction::CopyCodeBlock(block_idx),
                            });
                        }
                    }
                    BlockChrome::QuoteBox {
                        box_h,
                        accent,
                        tinted_bg,
                    } => {
                        if *tinted_bg {
                            fill_rect(
                                pixmap,
                                RectF::new(col_x, cursor_y, col_w, *box_h),
                                *accent,
                                if palette.is_dark { 28 } else { 22 },
                                Some(doc_clip),
                            );
                        } else {
                            fill_rect(
                                pixmap,
                                RectF::new(col_x, cursor_y, col_w, *box_h),
                                palette.bg_code,
                                130,
                                Some(doc_clip),
                            );
                        }
                        fill_rect(
                            pixmap,
                            RectF::new(col_x, cursor_y, (4.0 * doc_scale).max(3.0), *box_h),
                            *accent,
                            255,
                            Some(doc_clip),
                        );
                    }
                    BlockChrome::ListChrome { checkboxes } => {
                        for cb in checkboxes {
                            let cb_rect =
                                RectF::new(col_x + cb.rel_x, cursor_y + cb.rel_y, cb.size, cb.size);
                            if cb_rect.y >= doc_clip.y
                                && cb_rect.y + cb_rect.h <= doc_clip.y + doc_clip.h
                            {
                                draw_task_checkbox(
                                    pixmap, cb_rect, cb.checked, &palette, doc_scale,
                                );
                            }
                        }
                    }
                    BlockChrome::TableGrid {
                        table_w,
                        table_h,
                        col_x: t_cols,
                        row_y: t_rows,
                    } => {
                        if let (Some(&y0), Some(&y1)) = (t_rows.first(), t_rows.get(1)) {
                            fill_rect(
                                pixmap,
                                RectF::new(block_x, cursor_y + y0, *table_w, y1 - y0),
                                palette.bg_chrome,
                                255,
                                Some(doc_clip),
                            );
                        }
                        for r in 1..t_rows.len().saturating_sub(1) {
                            if r % 2 == 0
                                && let (Some(&y0), Some(&y1)) = (t_rows.get(r), t_rows.get(r + 1))
                            {
                                fill_rect(
                                    pixmap,
                                    RectF::new(block_x, cursor_y + y0, *table_w, y1 - y0),
                                    palette.bg_code,
                                    160,
                                    Some(doc_clip),
                                );
                            }
                        }
                        for &ry in t_rows {
                            let gy = cursor_y + ry;
                            if gy >= doc_clip.y && gy <= doc_clip.y + doc_clip.h {
                                draw_line(
                                    pixmap,
                                    block_x,
                                    gy,
                                    block_x + *table_w,
                                    gy,
                                    1.0,
                                    palette.border,
                                    210,
                                );
                            }
                        }
                        for &cx in t_cols {
                            fill_rect(
                                pixmap,
                                RectF::new(block_x + cx, cursor_y, 1.0, *table_h),
                                palette.border,
                                210,
                                Some(doc_clip),
                            );
                        }
                    }
                    BlockChrome::ThematicRule { line_y } => {
                        let y = cursor_y + *line_y;
                        if y >= doc_clip.y && y <= doc_clip.y + doc_clip.h {
                            draw_line(
                                pixmap,
                                col_x,
                                y,
                                col_x + col_w,
                                y,
                                (1.5 * doc_scale).max(1.0),
                                palette.border,
                                220,
                            );
                        }
                    }
                }

                for pb in &mut shaped.buffers {
                    let bx = block_x + pb.rel_x;
                    let by = cursor_y + pb.rel_y;
                    if by + pb.height < doc_clip.y || by > doc_clip.y + doc_clip.h {
                        continue;
                    }
                    let effective_clip = if let Some((rx, ry, rw, rh)) = pb.clip_rect {
                        let x0 = (block_x + rx).max(doc_clip.x);
                        let y0 = (cursor_y + ry).max(doc_clip.y);
                        let x1 = (block_x + rx + rw).min(doc_clip.x + doc_clip.w);
                        let y1 = (cursor_y + ry + rh).min(doc_clip.y + doc_clip.h);
                        if x1 <= x0 || y1 <= y0 {
                            continue;
                        }
                        RectF::new(x0, y0, x1 - x0, y1 - y0)
                    } else {
                        doc_clip
                    };
                    draw_shaped_buffer(
                        pixmap,
                        &mut self.font_system,
                        &mut self.swash_cache,
                        &mut pb.buffer,
                        bx,
                        by,
                        pb.default_color,
                        &palette,
                        highlight_query,
                        is_active_hit,
                        effective_clip,
                    );
                }

                let vis_y0 = cursor_y.max(doc_clip.y);
                let vis_y1 = (cursor_y + block_h).min(doc_clip.y + doc_clip.h);
                if vis_y1 > vis_y0 {
                    hits.push(HitRegion {
                        rect: RectF::new(block_x, vis_y0, block_w, vis_y1 - vis_y0),
                        action: HitAction::SelectBlock(block_idx),
                    });
                }
            }

            cursor_y += block_h;
        }

        start_idx..end_idx
    }

    fn paint_quicklook_header(
        &mut self,
        pixmap: &mut Pixmap,
        state: &ViewerState,
        rect: RectF,
        ui_scale: f32,
    ) {
        let palette = state.palette;
        fill_rect(pixmap, rect, palette.bg_chrome, 255, None);
        fill_rect(pixmap, rect, palette.accent, 28, None);
        draw_line(
            pixmap,
            rect.x,
            rect.y + rect.h - 1.0,
            rect.x + rect.w,
            rect.y + rect.h - 1.0,
            1.0,
            palette.accent,
            180,
        );
        let header = format!(
            "QUICKLOOK  ·  {}  ·  Esc / Space / q to close",
            state.doc_title
        );
        self.draw_ui_label(
            pixmap,
            &header,
            rect.x + 14.0 * ui_scale,
            rect.y + 7.0 * ui_scale,
            (rect.w - 28.0 * ui_scale).max(40.0),
            12.5 * ui_scale,
            palette.accent,
            true,
            false,
            rect,
        );
    }

    fn paint_search_bar(
        &mut self,
        pixmap: &mut Pixmap,
        index: &DocumentIndex,
        state: &ViewerState,
        rect: RectF,
        ui_scale: f32,
    ) {
        let palette = state.palette;
        fill_rect(pixmap, rect, palette.bg_chrome, 255, None);
        draw_line(
            pixmap,
            rect.x,
            rect.y + rect.h - 1.0,
            rect.x + rect.w,
            rect.y + rect.h - 1.0,
            1.0,
            palette.border,
            255,
        );

        let box_rect = RectF::new(
            rect.x + 14.0 * ui_scale,
            rect.y + 5.0 * ui_scale,
            (380.0 * ui_scale).min(rect.w - 28.0 * ui_scale),
            (rect.h - 10.0 * ui_scale).max(16.0),
        );
        fill_rounded_rect(pixmap, box_rect, 4.0 * ui_scale, palette.bg_canvas, 255);
        stroke_rounded_rect(pixmap, box_rect, 4.0 * ui_scale, 1.2, palette.accent, 230);

        let prompt = format!("Find: {}|", state.search_query);
        self.draw_ui_label(
            pixmap,
            &prompt,
            box_rect.x + 8.0 * ui_scale,
            box_rect.y + 3.0 * ui_scale,
            box_rect.w - 16.0 * ui_scale,
            12.5 * ui_scale,
            palette.fg_primary,
            false,
            false,
            box_rect,
        );

        let status = if state.search_pending_enter {
            String::from("Large file (>1 MiB): Press Enter to search")
        } else if state.search_query.trim().is_empty() {
            if index.byte_len() > crate::state::INSTANT_SEARCH_MAX_BYTES {
                String::from("Type query and press Enter  (Esc: close)")
            } else {
                String::from("Type to search  (Enter/n: next, Shift+Enter/N: prev, Esc: close)")
            }
        } else if state.search_hits.is_empty() {
            String::from("0 matches")
        } else {
            let cur = state.active_hit.map_or(1, |i| i + 1);
            let total_occ: usize = state.search_hits.iter().map(|h| h.match_count).sum();
            format!(
                "Block {cur}/{} ({total_occ} occurrences)  ·  Enter: next  Shift+Enter: prev",
                state.search_hits.len()
            )
        };

        let status_x = box_rect.x + box_rect.w + 14.0 * ui_scale;
        if status_x + 60.0 < rect.w {
            self.draw_ui_label(
                pixmap,
                &status,
                status_x,
                rect.y + 8.0 * ui_scale,
                rect.w - status_x - 12.0 * ui_scale,
                12.0 * ui_scale,
                palette.fg_muted,
                false,
                false,
                rect,
            );
        }
    }

    fn paint_status_bar(
        &mut self,
        pixmap: &mut Pixmap,
        index: &DocumentIndex,
        state: &ViewerState,
        rect: RectF,
        ui_scale: f32,
    ) {
        let palette = state.palette;
        fill_rect(pixmap, rect, palette.bg_chrome, 255, None);
        draw_line(
            pixmap,
            rect.x,
            rect.y,
            rect.x + rect.w,
            rect.y,
            1.0,
            palette.border,
            255,
        );

        let theme_name = if palette.is_dark {
            "Breeze Dark"
        } else {
            "Breeze Light"
        };
        let block_pos = if index.is_empty() {
            String::from("0/0")
        } else {
            format!("{}/{}", state.anchor.block_index + 1, index.block_count())
        };
        let size_str = format_bytes(index.byte_len());
        let extra = if let Some(ref toast) = state.status_toast {
            format!("  ·  {toast}")
        } else {
            String::from("  ·  /:find  t:toc  d:theme  y:copy  +/-:zoom  r:reload  q:quit")
        };

        let summary = format!(
            "{}  |  {size_str}  |  Block {block_pos}  |  Cache {}/{}  |  {}%  |  {theme_name}{extra}",
            state.doc_title,
            self.block_cache.len(),
            self.block_cache.capacity(),
            state.zoom_pct
        );

        self.draw_ui_label(
            pixmap,
            &summary,
            rect.x + 12.0 * ui_scale,
            rect.y + 5.0 * ui_scale,
            (rect.w - 24.0 * ui_scale).max(40.0),
            12.0 * ui_scale,
            palette.fg_muted,
            false,
            false,
            rect,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ui_label(
        &mut self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        font_size: f32,
        color: Rgb,
        bold: bool,
        mono: bool,
        clip: RectF,
    ) {
        if max_w <= 4.0 {
            return;
        }
        let single_line: String = text.chars().filter(|&c| c != '\n' && c != '\r').collect();
        let metrics = Metrics::new(font_size.max(8.0), (font_size * 1.35).max(10.0));
        let mut attrs = Attrs::new()
            .family(if mono {
                Family::Monospace
            } else {
                Family::SansSerif
            })
            .color(CtColor::rgb(color.r, color.g, color.b));
        if bold {
            attrs = attrs.weight(Weight::BOLD);
        }

        {
            let mut borrowed = self.ui_label_buffer.borrow_with(&mut self.font_system);
            borrowed.set_metrics_and_size(metrics, Some(max_w * 4.0), Some(font_size * 1.6));
            borrowed.set_text(&single_line, &attrs, Shaping::Advanced, None);
            borrowed.shape_until_scroll(false);
        }

        let text_clip = RectF::new(
            x.max(clip.x),
            y.max(clip.y),
            (x + max_w).min(clip.x + clip.w) - x.max(clip.x),
            (clip.y + clip.h) - y.max(clip.y),
        );
        if text_clip.w <= 0.0 || text_clip.h <= 0.0 {
            return;
        }

        let palette = BreezePalette::breeze_dark();
        draw_shaped_buffer(
            pixmap,
            &mut self.font_system,
            &mut self.swash_cache,
            &mut self.ui_label_buffer,
            x,
            y,
            color,
            &palette,
            None,
            false,
            text_clip,
        );
    }
}

fn estimate_block_height(entry: &BlockEntry, chars_per_line: f32, scale: f32) -> f32 {
    let bytes = entry.byte_range.len() as f32;
    let line_h = 23.0 * scale;
    match entry.kind {
        ChunkKind::Heading(1) => 56.0 * scale,
        ChunkKind::Heading(2) => 46.0 * scale,
        ChunkKind::Heading(_) => 34.0 * scale,
        ChunkKind::ThematicBreak => 20.0 * scale,
        ChunkKind::CodeFence => {
            let approx_lines = (bytes / 38.0).clamp(2.0, 90.0);
            approx_lines * (19.0 * scale) + 52.0 * scale
        }
        ChunkKind::Table => {
            let approx_rows = (bytes / 55.0).clamp(2.0, 60.0);
            approx_rows * (28.0 * scale) + 24.0 * scale
        }
        ChunkKind::BlockQuote => {
            let lines = (bytes / chars_per_line).ceil().max(1.0);
            lines * line_h + 40.0 * scale
        }
        ChunkKind::List | ChunkKind::Paragraph => {
            let lines = (bytes / chars_per_line).ceil().max(1.0);
            lines * line_h + 14.0 * scale
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_scrollbar(
    pixmap: &mut Pixmap,
    track: RectF,
    viewport_h: f32,
    total_doc_h: f32,
    scroll_y: f32,
    max_scroll_y: f32,
    palette: &BreezePalette,
    ui_scale: f32,
) {
    fill_rect(pixmap, track, palette.bg_chrome, 200, None);
    let denom = total_doc_h.max(viewport_h).max(1.0);
    let ratio = (viewport_h / denom).clamp(0.04, 1.0);
    let thumb_h = (track.h * ratio).max(28.0 * ui_scale).min(track.h);
    let pos_frac = if max_scroll_y > 0.5 {
        (scroll_y / max_scroll_y).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thumb_y = track.y + pos_frac * (track.h - thumb_h);
    let pad = (2.5 * ui_scale).round();
    fill_rounded_rect(
        pixmap,
        RectF::new(
            track.x + pad,
            thumb_y,
            (track.w - pad * 2.0).max(3.0),
            thumb_h,
        ),
        3.0 * ui_scale,
        palette.fg_muted,
        165,
    );
}

fn format_bytes(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
