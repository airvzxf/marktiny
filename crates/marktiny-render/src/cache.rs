//! Bounded 96-block LRU cache of shaped `cosmic_text::Buffer` layouts.

use std::collections::VecDeque;

use cosmic_text::{
    Align, Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, Style,
    UnderlineStyle, Weight, Wrap,
};
use marktiny_core::{
    AlertKind, BreezePalette, DocumentIndex, ParsedBlock, Rgb, TableAlignment, TextSpan,
    ViewerConfig, parse_block,
};

/// Default bounded capacity of the shaped-block LRU cache (96 blocks).
pub const DEFAULT_BLOCK_CACHE_CAP: usize = 96;

/// Metadata tag set on [`Attrs::metadata`] for inline code spans
/// so the painter can draw subtle pill backgrounds behind inline code runs.
pub const INLINE_CODE_METADATA: usize = 1;

/// Cache lookup key combining block identity, available content width, zoom, and theme polarity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockCacheKey {
    /// Block index in [`DocumentIndex`].
    pub block_index: usize,
    /// Available content width in physical pixels.
    pub width_px: u32,
    /// Zoom percentage (`60..=220`).
    pub zoom_pct: u16,
    /// Theme polarity (`true` = dark, `false` = light).
    pub is_dark: bool,
}

/// A shaped `cosmic_text::Buffer` positioned relative to the top-left of its parent block.
#[derive(Debug)]
pub struct PositionedBuffer {
    /// X offset relative to the block origin.
    pub rel_x: f32,
    /// Y offset relative to the block origin.
    pub rel_y: f32,
    /// Measured height of this buffer in physical pixels.
    pub height: f32,
    /// Optional clip rectangle `(x, y, w, h)` relative to the block origin (used for table cells).
    pub clip_rect: Option<(f32, f32, f32, f32)>,
    /// Default fallback text color for uncolored glyphs.
    pub default_color: Rgb,
    /// Shaped `cosmic-text` buffer ready for rasterization.
    pub buffer: Buffer,
}

/// Task checkbox graphic positioned relative to the block origin.
#[derive(Debug, Clone, Copy)]
pub struct TaskCheckboxVisual {
    /// X offset relative to the block origin.
    pub rel_x: f32,
    /// Y offset relative to the block origin.
    pub rel_y: f32,
    /// Square edge size in pixels.
    pub size: f32,
    /// Whether the checkbox is checked (`[x]`).
    pub checked: bool,
}

/// Extra chrome decoration for specific block variants.
#[derive(Debug)]
pub enum BlockChrome {
    /// Plain paragraph or minor heading without extra vector chrome.
    None,
    /// Major heading (`H1` or `H2`) with a bottom divider rule at `rule_y`.
    HeadingRule {
        /// Y offset of the underline divider relative to the block origin.
        rule_y: f32,
    },
    /// Fenced code block card with language header and clickable `Copy` badge.
    CodeCard {
        /// Card height in pixels (excluding trailing block spacing).
        card_h: f32,
        /// Header strip height in pixels.
        header_h: f32,
        /// Relative rectangle `(x, y, w, h)` of the clickable `Copy` badge.
        copy_btn: (f32, f32, f32, f32),
    },
    /// Blockquote or GitHub alert callout box.
    QuoteBox {
        /// Box height in pixels (excluding trailing block spacing).
        box_h: f32,
        /// Left accent bar color.
        accent: Rgb,
        /// Whether to fill a tinted callout card background.
        tinted_bg: bool,
    },
    /// List block with vector task checkboxes.
    ListChrome {
        /// Checkboxes to draw in vector paths.
        checkboxes: Vec<TaskCheckboxVisual>,
    },
    /// Bordered GFM table grid geometry.
    TableGrid {
        /// Total table grid width.
        table_w: f32,
        /// Total table grid height (excluding trailing spacing).
        table_h: f32,
        /// Column X boundaries (`len == num_cols + 1`).
        col_x: Vec<f32>,
        /// Row Y boundaries (`len == 1 + num_body_rows + 1`, where row `0` is header).
        row_y: Vec<f32>,
    },
    /// Horizontal thematic break line at `line_y`.
    ThematicRule {
        /// Y offset of the horizontal rule relative to the block origin.
        line_y: f32,
    },
}

/// Fully shaped, ready-to-paint layout for a single Markdown block.
#[derive(Debug)]
pub struct ShapedBlock {
    /// Lookup key that produced this entry.
    pub key: BlockCacheKey,
    /// Total vertical advance of the block (including bottom margin) in physical pixels.
    pub total_height: f32,
    /// Whether this block is a fenced code block eligible for `CopyCodeBlock`.
    pub is_code_block: bool,
    /// Vector chrome metadata for this block.
    pub chrome: BlockChrome,
    /// Shaped text buffers belonging to this block.
    pub buffers: Vec<PositionedBuffer>,
}

/// Bounded LRU cache of shaped Markdown blocks.
#[derive(Debug)]
pub struct ShapedBlockCache {
    capacity: usize,
    entries: VecDeque<ShapedBlock>,
}

impl ShapedBlockCache {
    /// Creates a bounded LRU cache with `capacity` (minimum `8`).
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(8);
        Self {
            capacity: cap,
            entries: VecDeque::with_capacity(cap),
        }
    }

    /// Clears all cached shaped blocks.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Selectively evicts only changed block indices during incremental live-reload.
    pub fn invalidate_blocks(&mut self, changed_blocks: &[u32]) {
        if changed_blocks.is_empty() {
            return;
        }
        self.entries.retain(|entry| {
            let idx = entry.key.block_index as u32;
            !changed_blocks.contains(&idx)
        });
    }

    /// Returns the number of currently cached shaped blocks.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the cache holds zero blocks.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the maximum capacity of the cache.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Retrieves a mutable shaped block from the LRU cache or parses and shapes it on demand.
    pub fn get_or_shape_mut(
        &mut self,
        font_system: &mut FontSystem,
        index: &DocumentIndex,
        key: BlockCacheKey,
        palette: &BreezePalette,
        config: &ViewerConfig,
        scale: f32,
    ) -> Option<&mut ShapedBlock> {
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            if pos > 0
                && let Some(hit) = self.entries.remove(pos)
            {
                self.entries.push_front(hit);
            }
            return self.entries.front_mut();
        }

        let slice = index.slice_str(key.block_index)?;
        let parsed = parse_block(slice);
        let shaped = shape_parsed_block(font_system, key, &parsed, palette, config, scale);

        if self.entries.len() >= self.capacity {
            self.entries.pop_back();
        }
        self.entries.push_front(shaped);
        self.entries.front_mut()
    }
}

fn to_ct_color(rgb: Rgb) -> CtColor {
    CtColor::rgb(rgb.r, rgb.g, rgb.b)
}

fn measure_buffer_height(buffer: &Buffer, min_line_h: f32) -> f32 {
    let mut max_bottom = 0.0f32;
    let mut any = false;
    for run in buffer.layout_runs() {
        any = true;
        let bottom = run.line_top + run.line_height;
        if bottom > max_bottom {
            max_bottom = bottom;
        }
    }
    if any {
        max_bottom.max(min_line_h)
    } else {
        min_line_h
    }
}

#[allow(clippy::too_many_arguments)]
fn shape_rich_spans(
    font_system: &mut FontSystem,
    spans: &[TextSpan],
    width: f32,
    font_size: f32,
    line_height: f32,
    base_weight: Weight,
    default_fg: Rgb,
    palette: &BreezePalette,
    align: Option<Align>,
) -> (Buffer, f32) {
    let metrics = Metrics::new(font_size.max(8.0), line_height.max(10.0));
    let mut buffer = Buffer::new(font_system, metrics);

    let default_attrs = Attrs::new()
        .family(Family::SansSerif)
        .weight(base_weight)
        .color(to_ct_color(default_fg));

    {
        let mut borrowed = buffer.borrow_with(font_system);
        borrowed.set_wrap(Wrap::WordOrGlyph);
        borrowed.set_size(Some(width.max(8.0)), None);
        if spans.is_empty() {
            borrowed.set_text("", &default_attrs, Shaping::Advanced, align);
        } else {
            let rich: Vec<(&str, Attrs<'_>)> = spans
                .iter()
                .map(|span| {
                    let mut attrs = default_attrs.clone();
                    if span.style.code {
                        attrs = attrs
                            .family(Family::Monospace)
                            .metadata(INLINE_CODE_METADATA);
                    }
                    if span.style.bold {
                        attrs = attrs.weight(Weight::BOLD);
                    }
                    if span.style.italic {
                        attrs = attrs.style(Style::Italic);
                    }
                    if span.style.strikethrough {
                        attrs = attrs.strikethrough();
                    }
                    if span.link.is_some() {
                        attrs = attrs
                            .color(to_ct_color(palette.link))
                            .underline(UnderlineStyle::Single)
                            .underline_color(to_ct_color(palette.link));
                    }
                    (span.text.as_str(), attrs)
                })
                .collect();
            borrowed.set_rich_text(rich, &default_attrs, Shaping::Advanced, align);
        }
        borrowed.shape_until_scroll(false);
    }

    let h = measure_buffer_height(&buffer, line_height);
    (buffer, h)
}

fn shape_plain_mono(
    font_system: &mut FontSystem,
    text: &str,
    width: f32,
    font_size: f32,
    line_height: f32,
    color: Rgb,
    bold: bool,
) -> (Buffer, f32) {
    let metrics = Metrics::new(font_size.max(8.0), line_height.max(10.0));
    let mut buffer = Buffer::new(font_system, metrics);
    let mut attrs = Attrs::new()
        .family(Family::Monospace)
        .color(to_ct_color(color));
    if bold {
        attrs = attrs.weight(Weight::BOLD);
    }
    {
        let mut borrowed = buffer.borrow_with(font_system);
        borrowed.set_wrap(Wrap::WordOrGlyph);
        borrowed.set_size(Some(width.max(8.0)), None);
        borrowed.set_text(text, &attrs, Shaping::Advanced, None);
        borrowed.shape_until_scroll(false);
    }
    let h = measure_buffer_height(&buffer, line_height);
    (buffer, h)
}

fn shape_parsed_block(
    font_system: &mut FontSystem,
    key: BlockCacheKey,
    parsed: &ParsedBlock,
    palette: &BreezePalette,
    config: &ViewerConfig,
    scale: f32,
) -> ShapedBlock {
    let width = (key.width_px as f32).max(120.0);
    let base_fs = config.font_size * scale;
    let base_lh = base_fs * config.line_height;
    let block_gap = (12.0 * scale).round();

    match parsed {
        ParsedBlock::Heading { level, spans } => {
            let mult = match level {
                1 => 1.75,
                2 => 1.45,
                3 => 1.25,
                4 => 1.10,
                5 => 1.0,
                _ => 0.95,
            };
            let fs = base_fs * mult;
            let lh = fs * 1.32;
            let top_pad = if *level <= 2 {
                10.0 * scale
            } else {
                6.0 * scale
            };
            let fg = if *level == 6 {
                palette.fg_muted
            } else {
                palette.fg_primary
            };
            let (buf, h) = shape_rich_spans(
                font_system,
                spans,
                width,
                fs,
                lh,
                Weight::BOLD,
                fg,
                palette,
                None,
            );
            let mut total = top_pad + h;
            let chrome = if *level <= 2 {
                let rule_y = total + 6.0 * scale;
                total = rule_y + 2.0 * scale + block_gap;
                BlockChrome::HeadingRule { rule_y }
            } else {
                total += (8.0 * scale).round();
                BlockChrome::None
            };
            ShapedBlock {
                key,
                total_height: total,
                is_code_block: false,
                chrome,
                buffers: vec![PositionedBuffer {
                    rel_x: 0.0,
                    rel_y: top_pad,
                    height: h,
                    clip_rect: None,
                    default_color: fg,
                    buffer: buf,
                }],
            }
        }

        ParsedBlock::Paragraph { spans } => {
            let (buf, h) = shape_rich_spans(
                font_system,
                spans,
                width,
                base_fs,
                base_lh,
                Weight::NORMAL,
                palette.fg_primary,
                palette,
                None,
            );
            ShapedBlock {
                key,
                total_height: h + block_gap,
                is_code_block: false,
                chrome: BlockChrome::None,
                buffers: vec![PositionedBuffer {
                    rel_x: 0.0,
                    rel_y: 0.0,
                    height: h,
                    clip_rect: None,
                    default_color: palette.fg_primary,
                    buffer: buf,
                }],
            }
        }

        ParsedBlock::CodeBlock { language, code } => {
            let pad_x = 14.0 * scale;
            let pad_y = 10.0 * scale;
            let header_h = (26.0 * scale).round();
            let code_fs = (base_fs * 0.90).max(9.0);
            let code_lh = code_fs * 1.42;

            let lang_label = language.as_deref().unwrap_or("code");
            let (lang_buf, lang_h) = shape_plain_mono(
                font_system,
                lang_label,
                (width - pad_x * 2.0 - 70.0 * scale).max(40.0),
                (base_fs * 0.78).max(8.5),
                header_h * 0.75,
                palette.fg_muted,
                true,
            );

            let copy_w = (54.0 * scale).round();
            let copy_h = (19.0 * scale).round();
            let copy_x = (width - copy_w - 10.0 * scale).max(pad_x);
            let copy_y = ((header_h - copy_h) * 0.5).max(2.0);
            let (copy_buf, copy_th) = shape_plain_mono(
                font_system,
                "Copy",
                copy_w,
                (base_fs * 0.74).max(8.0),
                copy_h * 0.85,
                palette.accent,
                true,
            );

            let trimmed_code = code.strip_suffix('\n').unwrap_or(code.as_str());
            let (code_buf, code_h) = shape_plain_mono(
                font_system,
                trimmed_code,
                (width - pad_x * 2.0).max(60.0),
                code_fs,
                code_lh,
                palette.fg_primary,
                false,
            );

            let card_h = header_h + pad_y + code_h + pad_y;
            ShapedBlock {
                key,
                total_height: card_h + block_gap,
                is_code_block: true,
                chrome: BlockChrome::CodeCard {
                    card_h,
                    header_h,
                    copy_btn: (copy_x, copy_y, copy_w, copy_h),
                },
                buffers: vec![
                    PositionedBuffer {
                        rel_x: pad_x,
                        rel_y: ((header_h - lang_h) * 0.5).max(2.0),
                        height: lang_h,
                        clip_rect: None,
                        default_color: palette.fg_muted,
                        buffer: lang_buf,
                    },
                    PositionedBuffer {
                        rel_x: copy_x + 9.0 * scale,
                        rel_y: copy_y + ((copy_h - copy_th) * 0.5).max(1.0),
                        height: copy_th,
                        clip_rect: None,
                        default_color: palette.accent,
                        buffer: copy_buf,
                    },
                    PositionedBuffer {
                        rel_x: pad_x,
                        rel_y: header_h + pad_y,
                        height: code_h,
                        clip_rect: None,
                        default_color: palette.fg_primary,
                        buffer: code_buf,
                    },
                ],
            }
        }

        ParsedBlock::BlockQuote { alert, paragraphs } => {
            let pad_left = 18.0 * scale;
            let pad_right = 14.0 * scale;
            let pad_y = 10.0 * scale;
            let inner_w = (width - pad_left - pad_right).max(60.0);
            let mut buffers = Vec::new();
            let mut cursor_y = pad_y;

            let (accent, tinted_bg) = match alert {
                Some(kind) => (palette.alert_color(*kind), true),
                None => (palette.accent, false),
            };

            if let Some(kind) = alert {
                let badge_label = alert_badge_title(*kind);
                let badge_spans = [TextSpan {
                    text: String::from(badge_label),
                    style: marktiny_core::InlineStyle {
                        bold: true,
                        ..marktiny_core::InlineStyle::default()
                    },
                    link: None,
                }];
                let (b_buf, b_h) = shape_rich_spans(
                    font_system,
                    &badge_spans,
                    inner_w,
                    base_fs * 0.92,
                    base_fs * 1.25,
                    Weight::BOLD,
                    accent,
                    palette,
                    None,
                );
                buffers.push(PositionedBuffer {
                    rel_x: pad_left,
                    rel_y: cursor_y,
                    height: b_h,
                    clip_rect: None,
                    default_color: accent,
                    buffer: b_buf,
                });
                cursor_y += b_h + 4.0 * scale;
            }

            let fg = if alert.is_some() {
                palette.fg_primary
            } else {
                palette.fg_muted
            };
            for (idx, para) in paragraphs.iter().enumerate() {
                if idx > 0 {
                    cursor_y += 6.0 * scale;
                }
                let (p_buf, p_h) = shape_rich_spans(
                    font_system,
                    para,
                    inner_w,
                    base_fs,
                    base_lh,
                    Weight::NORMAL,
                    fg,
                    palette,
                    None,
                );
                buffers.push(PositionedBuffer {
                    rel_x: pad_left,
                    rel_y: cursor_y,
                    height: p_h,
                    clip_rect: None,
                    default_color: fg,
                    buffer: p_buf,
                });
                cursor_y += p_h;
            }

            let box_h = (cursor_y + pad_y).max(28.0 * scale);
            ShapedBlock {
                key,
                total_height: box_h + block_gap,
                is_code_block: false,
                chrome: BlockChrome::QuoteBox {
                    box_h,
                    accent,
                    tinted_bg,
                },
                buffers,
            }
        }

        ParsedBlock::List { items, .. } => {
            let indent_step = 22.0 * scale;
            let marker_gutter = 24.0 * scale;
            let item_gap = 4.0 * scale;
            let mut cursor_y = 0.0f32;
            let mut buffers = Vec::with_capacity(items.len() * 2);
            let mut checkboxes = Vec::new();

            for item in items {
                let indent = (item.depth.min(6) as f32) * indent_step;
                let text_x = indent + marker_gutter;
                let text_w = (width - text_x).max(60.0);

                if let Some(checked) = item.checked {
                    let box_size = (13.0 * scale).round();
                    checkboxes.push(TaskCheckboxVisual {
                        rel_x: indent + 3.0 * scale,
                        rel_y: cursor_y + ((base_lh - box_size) * 0.5).max(1.0),
                        size: box_size,
                        checked,
                    });
                } else {
                    let marker_str = match item.number {
                        Some(n) => format!("{n}."),
                        None => {
                            let bullet = match item.depth % 3 {
                                0 => "•",
                                1 => "◦",
                                _ => "▪",
                            };
                            String::from(bullet)
                        }
                    };
                    let (m_buf, m_h) = shape_rich_spans(
                        font_system,
                        &[TextSpan::plain(marker_str)],
                        marker_gutter,
                        base_fs,
                        base_lh,
                        Weight::BOLD,
                        palette.accent,
                        palette,
                        None,
                    );
                    buffers.push(PositionedBuffer {
                        rel_x: indent,
                        rel_y: cursor_y,
                        height: m_h,
                        clip_rect: None,
                        default_color: palette.accent,
                        buffer: m_buf,
                    });
                }

                let (i_buf, i_h) = shape_rich_spans(
                    font_system,
                    &item.spans,
                    text_w,
                    base_fs,
                    base_lh,
                    Weight::NORMAL,
                    palette.fg_primary,
                    palette,
                    None,
                );
                buffers.push(PositionedBuffer {
                    rel_x: text_x,
                    rel_y: cursor_y,
                    height: i_h,
                    clip_rect: None,
                    default_color: palette.fg_primary,
                    buffer: i_buf,
                });
                cursor_y += i_h + item_gap;
            }

            ShapedBlock {
                key,
                total_height: cursor_y.max(base_lh) + (block_gap - item_gap).max(4.0),
                is_code_block: false,
                chrome: BlockChrome::ListChrome { checkboxes },
                buffers,
            }
        }

        ParsedBlock::Table {
            alignments,
            headers,
            rows,
        } => {
            let prose_w = (config.max_width * scale).max(240.0).min(width);
            shape_table_block(
                font_system,
                key,
                alignments,
                headers,
                rows,
                width,
                prose_w,
                base_fs,
                palette,
                scale,
                block_gap,
            )
        }

        ParsedBlock::ThematicBreak => {
            let h = (20.0 * scale).round();
            ShapedBlock {
                key,
                total_height: h,
                is_code_block: false,
                chrome: BlockChrome::ThematicRule { line_y: h * 0.5 },
                buffers: Vec::new(),
            }
        }
    }
}

fn measure_unwrapped_spans_width(
    font_system: &mut FontSystem,
    scratch: &mut Buffer,
    spans: &[TextSpan],
    base_weight: Weight,
    default_fg: Rgb,
    palette: &BreezePalette,
) -> f32 {
    if spans.is_empty() {
        return 0.0;
    }
    let default_attrs = Attrs::new()
        .family(Family::SansSerif)
        .weight(base_weight)
        .color(to_ct_color(default_fg));
    {
        let mut borrowed = scratch.borrow_with(font_system);
        borrowed.set_size(None, None);
        let rich: Vec<(&str, Attrs<'_>)> = spans
            .iter()
            .map(|span| {
                let mut attrs = default_attrs.clone();
                if span.style.code {
                    attrs = attrs
                        .family(Family::Monospace)
                        .metadata(INLINE_CODE_METADATA);
                }
                if span.style.bold {
                    attrs = attrs.weight(Weight::BOLD);
                }
                if span.style.italic {
                    attrs = attrs.style(Style::Italic);
                }
                if span.style.strikethrough {
                    attrs = attrs.strikethrough();
                }
                if span.link.is_some() {
                    attrs = attrs
                        .color(to_ct_color(palette.link))
                        .underline(UnderlineStyle::Single)
                        .underline_color(to_ct_color(palette.link));
                }
                (span.text.as_str(), attrs)
            })
            .collect();
        borrowed.set_rich_text(rich, &default_attrs, Shaping::Advanced, None);
        borrowed.shape_until_scroll(false);
    }

    let mut max_w = 0.0f32;
    for run in scratch.layout_runs() {
        for glyph in run.glyphs {
            let right = glyph.x + glyph.w;
            if right > max_w {
                max_w = right;
            }
        }
    }
    max_w
}

#[allow(clippy::too_many_arguments)]
fn shape_table_block(
    font_system: &mut FontSystem,
    key: BlockCacheKey,
    alignments: &[TableAlignment],
    headers: &[Vec<TextSpan>],
    rows: &[Vec<Vec<TextSpan>>],
    max_table_w: f32,
    prose_w: f32,
    base_fs: f32,
    palette: &BreezePalette,
    scale: f32,
    block_gap: f32,
) -> ShapedBlock {
    let num_cols = headers
        .len()
        .max(alignments.len())
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);

    let cell_fs = (base_fs * 0.92).max(9.0);
    let cell_lh = cell_fs * 1.38;
    let cell_pad_x = if num_cols >= 8 {
        6.0 * scale
    } else if num_cols >= 6 {
        8.0 * scale
    } else {
        10.0 * scale
    };
    let cell_pad_y = 7.0 * scale;
    let safety_px = (5.0 * scale).ceil();

    let mut scratch = Buffer::new(font_system, Metrics::new(cell_fs, cell_lh));
    let mut max_text_w = vec![0.0f32; num_cols];
    let mut max_chars = vec![0usize; num_cols];
    let mut hdr_word_w = vec![0.0f32; num_cols];

    for c in 0..num_cols {
        if let Some(spans) = headers.get(c) {
            let w = measure_unwrapped_spans_width(
                font_system,
                &mut scratch,
                spans,
                Weight::BOLD,
                palette.fg_primary,
                palette,
            );
            if let Some(slot) = max_text_w.get_mut(c) {
                *slot = slot.max(w);
            }
            let chars: usize = spans.iter().map(|s| s.text.chars().count()).sum();
            if let Some(slot) = max_chars.get_mut(c) {
                *slot = (*slot).max(chars);
            }

            let mut longest_word = String::new();
            let mut longest_len = 0usize;
            for span in spans {
                for word in span.text.split_whitespace() {
                    let wl = word.chars().count();
                    if wl > longest_len {
                        longest_len = wl;
                        longest_word.clear();
                        longest_word.push_str(word);
                    }
                }
            }
            if !longest_word.is_empty() {
                let word_span = [TextSpan::plain(longest_word)];
                let ww = measure_unwrapped_spans_width(
                    font_system,
                    &mut scratch,
                    &word_span,
                    Weight::BOLD,
                    palette.fg_primary,
                    palette,
                );
                if let Some(slot) = hdr_word_w.get_mut(c) {
                    *slot = slot.max(ww);
                }
            }
        }
    }

    for row in rows {
        for c in 0..num_cols {
            if let Some(spans) = row.get(c) {
                let w = measure_unwrapped_spans_width(
                    font_system,
                    &mut scratch,
                    spans,
                    Weight::NORMAL,
                    palette.fg_primary,
                    palette,
                );
                if let Some(slot) = max_text_w.get_mut(c) {
                    *slot = slot.max(w);
                }
                let chars: usize = spans.iter().map(|s| s.text.chars().count()).sum();
                if let Some(slot) = max_chars.get_mut(c) {
                    *slot = (*slot).max(chars);
                }
            }
        }
    }

    let natural_w: Vec<f32> = (0..num_cols)
        .map(|c| {
            let tw = max_text_w.get(c).copied().unwrap_or(0.0);
            (tw + safety_px + cell_pad_x * 2.0)
                .ceil()
                .max((26.0 * scale).ceil())
        })
        .collect();

    let ideal_min_w: Vec<f32> = (0..num_cols)
        .map(|c| {
            let nat = natural_w.get(c).copied().unwrap_or(32.0 * scale);
            let mc = max_chars.get(c).copied().unwrap_or(0);
            if mc <= 6 {
                nat
            } else {
                let hw = hdr_word_w.get(c).copied().unwrap_or(0.0);
                (hw.min(110.0 * scale) + safety_px + cell_pad_x * 2.0)
                    .ceil()
                    .min(nat)
                    .max((38.0 * scale).ceil())
            }
        })
        .collect();

    let sum_natural: f32 = natural_w.iter().sum();
    let col_widths: Vec<f32> = if sum_natural <= prose_w {
        if sum_natural >= prose_w * 0.55 {
            let ratio = prose_w / sum_natural.max(1.0);
            natural_w.iter().map(|&w| w * ratio).collect()
        } else {
            let ratio = (prose_w / sum_natural.max(1.0)).min(1.20);
            natural_w.iter().map(|&w| w * ratio).collect()
        }
    } else if sum_natural <= max_table_w {
        natural_w.clone()
    } else {
        let mut widths = ideal_min_w;
        let sum_min: f32 = widths.iter().sum();
        if sum_min > max_table_w {
            let compact_sum: f32 = (0..num_cols)
                .filter(|&c| max_chars.get(c).copied().unwrap_or(0) <= 5)
                .filter_map(|c| widths.get(c).copied())
                .sum();
            let flex_sum = (sum_min - compact_sum).max(0.0);
            if compact_sum < max_table_w * 0.35 && flex_sum > 1.0 {
                let flex_ratio = ((max_table_w - compact_sum) / flex_sum).max(0.1);
                for (c, cw) in widths.iter_mut().enumerate() {
                    if max_chars.get(c).copied().unwrap_or(0) > 5 {
                        *cw = (*cw * flex_ratio).max(20.0 * scale);
                    }
                }
            } else {
                let ratio = max_table_w / sum_min.max(1.0);
                for cw in &mut widths {
                    *cw *= ratio;
                }
            }
            let total_after: f32 = widths.iter().sum();
            if total_after > max_table_w && total_after > 1.0 {
                let ratio = max_table_w / total_after;
                for cw in &mut widths {
                    *cw *= ratio;
                }
            }
        } else {
            let mut rem = (max_table_w - sum_min).max(0.0);
            for _ in 0..3 {
                if rem <= 0.5 {
                    break;
                }
                let weight_sum: f32 = (0..num_cols)
                    .map(|c| {
                        let nat = natural_w.get(c).copied().unwrap_or(0.0);
                        let cur = widths.get(c).copied().unwrap_or(0.0);
                        if nat > cur + 0.5 {
                            (nat - cur).sqrt()
                        } else {
                            0.0
                        }
                    })
                    .sum();
                if weight_sum <= 0.001 {
                    break;
                }
                let snapshot_rem = rem;
                let mut used = 0.0f32;
                for c in 0..num_cols {
                    let nat = natural_w.get(c).copied().unwrap_or(0.0);
                    let cur = widths.get(c).copied().unwrap_or(0.0);
                    if nat <= cur + 0.5 {
                        continue;
                    }
                    let deficit = nat - cur;
                    let share = (snapshot_rem * deficit.sqrt() / weight_sum)
                        .min(deficit)
                        .min(rem);
                    if share > 0.0
                        && let Some(slot) = widths.get_mut(c)
                    {
                        *slot += share;
                        rem -= share;
                        used += share;
                    }
                }
                if used <= 0.25 {
                    break;
                }
            }
        }
        widths
    };

    let mut col_x = Vec::with_capacity(num_cols + 1);
    let mut acc_x = 0.0f32;
    col_x.push(0.0);
    for &cw in &col_widths {
        acc_x += cw;
        col_x.push(acc_x);
    }
    let table_w = acc_x;

    let mut buffers = Vec::with_capacity((rows.len() + 1) * num_cols);
    let mut row_y = Vec::with_capacity(rows.len() + 2);
    let mut cursor_y = 0.0f32;
    row_y.push(0.0);

    let hdr_top = cursor_y;
    let mut header_max_h = cell_lh;
    let mut hdr_cells: Vec<(f32, f32, f32, Buffer)> = Vec::with_capacity(num_cols);
    for c in 0..num_cols {
        let cw = col_widths.get(c).copied().unwrap_or(28.0 * scale);
        let inner_w = (cw - cell_pad_x * 2.0).max(8.0);
        let spans = headers.get(c).map_or(&[][..], Vec::as_slice);
        let align = map_table_align(alignments.get(c).copied().unwrap_or(TableAlignment::None));
        let (buf, h) = shape_rich_spans(
            font_system,
            spans,
            inner_w,
            cell_fs,
            cell_lh,
            Weight::BOLD,
            palette.fg_primary,
            palette,
            align,
        );
        if h > header_max_h {
            header_max_h = h;
        }
        let cx = col_x.get(c).copied().unwrap_or(0.0);
        hdr_cells.push((cx, cw, h, buf));
    }
    let full_hdr_h = (header_max_h + cell_pad_y * 2.0).ceil();
    for (cx, cw, h, buf) in hdr_cells {
        let rel_y = hdr_top + ((full_hdr_h - h) * 0.5).max(cell_pad_y * 0.5);
        buffers.push(PositionedBuffer {
            rel_x: cx + cell_pad_x,
            rel_y,
            height: h,
            clip_rect: Some((
                cx + 1.0,
                hdr_top + 1.0,
                (cw - 2.0).max(2.0),
                (full_hdr_h - 2.0).max(2.0),
            )),
            default_color: palette.fg_primary,
            buffer: buf,
        });
    }
    cursor_y += full_hdr_h;
    row_y.push(cursor_y);

    for row in rows {
        let row_top = cursor_y;
        let mut row_max_h = cell_lh;
        let mut row_cells: Vec<(f32, f32, f32, Buffer)> = Vec::with_capacity(num_cols);
        for c in 0..num_cols {
            let cw = col_widths.get(c).copied().unwrap_or(28.0 * scale);
            let inner_w = (cw - cell_pad_x * 2.0).max(8.0);
            let spans = row.get(c).map_or(&[][..], Vec::as_slice);
            let align = map_table_align(alignments.get(c).copied().unwrap_or(TableAlignment::None));
            let (buf, h) = shape_rich_spans(
                font_system,
                spans,
                inner_w,
                cell_fs,
                cell_lh,
                Weight::NORMAL,
                palette.fg_primary,
                palette,
                align,
            );
            if h > row_max_h {
                row_max_h = h;
            }
            let cx = col_x.get(c).copied().unwrap_or(0.0);
            row_cells.push((cx, cw, h, buf));
        }
        let full_row_h = (row_max_h + cell_pad_y * 2.0).ceil();
        for (cx, cw, h, buf) in row_cells {
            buffers.push(PositionedBuffer {
                rel_x: cx + cell_pad_x,
                rel_y: row_top + cell_pad_y,
                height: h,
                clip_rect: Some((
                    cx + 1.0,
                    row_top + 1.0,
                    (cw - 2.0).max(2.0),
                    (full_row_h - 2.0).max(2.0),
                )),
                default_color: palette.fg_primary,
                buffer: buf,
            });
        }
        cursor_y += full_row_h;
        row_y.push(cursor_y);
    }

    ShapedBlock {
        key,
        total_height: cursor_y + block_gap,
        is_code_block: false,
        chrome: BlockChrome::TableGrid {
            table_w,
            table_h: cursor_y,
            col_x,
            row_y,
        },
        buffers,
    }
}

const fn map_table_align(align: TableAlignment) -> Option<Align> {
    match align {
        TableAlignment::None | TableAlignment::Left => Some(Align::Left),
        TableAlignment::Center => Some(Align::Center),
        TableAlignment::Right => Some(Align::Right),
    }
}

const fn alert_badge_title(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Note => "Note",
        AlertKind::Tip => "Tip",
        AlertKind::Important => "Important",
        AlertKind::Warning => "Warning",
        AlertKind::Caution => "Caution",
    }
}
