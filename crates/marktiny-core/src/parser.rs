//! Lazy per-block `pulldown-cmark` parser producing structured spans, lists, tables,
//! GitHub alert callouts, and clean clipboard plain text.

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

/// GitHub-style admonition alert callout type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    /// Informational note (`[!NOTE]`).
    Note,
    /// Helpful suggestion (`[!TIP]`).
    Tip,
    /// Key requirement or important detail (`[!IMPORTANT]`).
    Important,
    /// Potential pitfall or warning (`[!WARNING]`).
    Warning,
    /// High-risk caution (`[!CAUTION]`).
    Caution,
}

impl AlertKind {
    /// Returns the uppercase display badge label for the alert.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }
}

/// Inline formatting flags active on a [`TextSpan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InlineStyle {
    /// Strong emphasis (`**bold**`).
    pub bold: bool,
    /// Emphasis (`*italic*`).
    pub italic: bool,
    /// GFM strikethrough (`~~strike~~`).
    pub strikethrough: bool,
    /// Inline monospace code span (`` `code` ``).
    pub code: bool,
}

/// Styled run of inline text, optionally attached to a hyperlink destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    /// Literal text content of the span.
    pub text: String,
    /// Active inline style attributes.
    pub style: InlineStyle,
    /// Optional hyperlink URL destination.
    pub link: Option<String>,
}

impl TextSpan {
    /// Creates a plain unstyled text span.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::default(),
            link: None,
        }
    }
}

/// Flattened representation of a possibly nested list item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// Zero-based nesting depth (`0` for top-level items).
    pub depth: usize,
    /// `true` if the item belongs to an ordered list.
    pub ordered: bool,
    /// Explicit item ordinal when `ordered` is `true`.
    pub number: Option<u64>,
    /// Task list checkbox state (`Some(true)` for `[x]`, `Some(false)` for `[ ]`).
    pub checked: Option<bool>,
    /// Styled inline spans for this item.
    pub spans: Vec<TextSpan>,
}

/// GFM table column alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    /// Default/unspecified alignment.
    None,
    /// Left-aligned (`:---`).
    Left,
    /// Center-aligned (`:---:`).
    Center,
    /// Right-aligned (`---:`).
    Right,
}

/// Structured representation of a single lazily parsed Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedBlock {
    /// Heading (`level` in `1..=6`).
    Heading {
        /// Heading level (`1..=6`).
        level: u8,
        /// Styled inline spans inside the heading.
        spans: Vec<TextSpan>,
    },
    /// Standard prose paragraph.
    Paragraph {
        /// Styled inline spans inside the paragraph.
        spans: Vec<TextSpan>,
    },
    /// Fenced or indented code block.
    CodeBlock {
        /// Optional language tag from the info string.
        language: Option<String>,
        /// Raw code body with internal blank lines preserved.
        code: String,
    },
    /// Blockquote or GitHub-style alert callout.
    BlockQuote {
        /// Recognized alert kind, if any.
        alert: Option<AlertKind>,
        /// Paragraphs contained within the blockquote.
        paragraphs: Vec<Vec<TextSpan>>,
    },
    /// Bullet, task, or ordered list (supporting nested items).
    List {
        /// `true` if the top-level list is ordered.
        ordered: bool,
        /// Ordered sequence of list items with nesting depths.
        items: Vec<ListItem>,
    },
    /// GFM table with alignments, header cells, and body rows.
    Table {
        /// Column alignments.
        alignments: Vec<TableAlignment>,
        /// Header row cells.
        headers: Vec<Vec<TextSpan>>,
        /// Body rows, each containing one cell per column.
        rows: Vec<Vec<Vec<TextSpan>>>,
    },
    /// Horizontal thematic break (`---`).
    ThematicBreak,
}

/// Extracts clean, clipboard-ready plain text from a [`ParsedBlock`].
///
/// For code blocks, returns the exact code body without Markdown fences.
#[must_use]
pub fn plain_text_for_copy(block: &ParsedBlock) -> String {
    match block {
        ParsedBlock::Heading { spans, .. } | ParsedBlock::Paragraph { spans } => {
            concat_spans(spans)
        }
        ParsedBlock::CodeBlock { code, .. } => code.clone(),
        ParsedBlock::BlockQuote { alert, paragraphs } => {
            let mut out = String::new();
            if let Some(kind) = alert {
                out.push('[');
                out.push_str(kind.label());
                out.push_str("]\n");
            }
            for (idx, para) in paragraphs.iter().enumerate() {
                if idx > 0 {
                    out.push_str("\n\n");
                }
                out.push_str(&concat_spans(para));
            }
            out
        }
        ParsedBlock::List { items, .. } => {
            let mut out = String::new();
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                }
                for _ in 0..item.depth {
                    out.push_str("  ");
                }
                if let Some(checked) = item.checked {
                    out.push_str(if checked { "[x] " } else { "[ ] " });
                } else if item.ordered {
                    out.push_str(&format!("{}. ", item.number.unwrap_or(1)));
                } else {
                    out.push_str("- ");
                }
                out.push_str(&concat_spans(&item.spans));
            }
            out
        }
        ParsedBlock::Table { headers, rows, .. } => {
            let mut lines = Vec::with_capacity(rows.len() + 1);
            if !headers.is_empty() {
                let header_line: Vec<String> = headers.iter().map(|c| concat_spans(c)).collect();
                lines.push(header_line.join("\t"));
            }
            for row in rows {
                let row_line: Vec<String> = row.iter().map(|c| concat_spans(c)).collect();
                lines.push(row_line.join("\t"));
            }
            lines.join("\n")
        }
        ParsedBlock::ThematicBreak => String::from("---"),
    }
}

fn concat_spans(spans: &[TextSpan]) -> String {
    let mut out = String::new();
    for s in spans {
        out.push_str(&s.text);
    }
    out
}

#[derive(Debug)]
struct ActiveList {
    ordered: bool,
    next_number: u64,
}

#[derive(Debug)]
struct ActiveItem {
    depth: usize,
    ordered: bool,
    number: Option<u64>,
    checked: Option<bool>,
    spans: Vec<TextSpan>,
    emitted: bool,
}

/// Parses a single indexed Markdown block slice lazily using `pulldown-cmark`.
#[must_use]
pub fn parse_block(slice: &str) -> ParsedBlock {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES;
    let parser = Parser::new_ext(slice, options);

    let mut style = InlineStyle::default();
    let mut link_stack: Vec<String> = Vec::new();

    let mut heading_level: Option<u8> = None;
    let mut in_code_block = false;
    let mut code_lang: Option<String> = None;
    let mut code_buf = String::new();

    let mut blockquote_depth: usize = 0;
    let mut seen_blockquote = false;
    let mut alert_kind: Option<AlertKind> = None;
    let mut quote_paragraphs: Vec<Vec<TextSpan>> = Vec::new();
    let mut current_quote_para: Vec<TextSpan> = Vec::new();

    let mut list_stack: Vec<ActiveList> = Vec::new();
    let mut top_list_ordered: Option<bool> = None;
    let mut list_items: Vec<ListItem> = Vec::new();
    let mut item_stack: Vec<ActiveItem> = Vec::new();

    let mut in_table = false;
    let mut in_table_head = false;
    let mut in_table_cell = false;
    let mut table_alignments: Vec<TableAlignment> = Vec::new();
    let mut table_headers: Vec<Vec<TextSpan>> = Vec::new();
    let mut table_rows: Vec<Vec<Vec<TextSpan>>> = Vec::new();
    let mut current_row: Vec<Vec<TextSpan>> = Vec::new();
    let mut current_cell: Vec<TextSpan> = Vec::new();

    let mut loose_spans: Vec<TextSpan> = Vec::new();
    let mut saw_rule = false;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    heading_level = Some(heading_level_to_u8(level));
                }
                Tag::Paragraph => {
                    if blockquote_depth > 0 && !current_quote_para.is_empty() {
                        quote_paragraphs.push(std::mem::take(&mut current_quote_para));
                    }
                    if blockquote_depth > 1 {
                        current_quote_para.push(TextSpan::plain("> ".repeat(blockquote_depth - 1)));
                    }
                }
                Tag::CodeBlock(kind) => {
                    in_code_block = true;
                    code_lang = match kind {
                        CodeBlockKind::Indented => None,
                        CodeBlockKind::Fenced(info) => {
                            let tag = info.split_whitespace().next().unwrap_or("");
                            if tag.is_empty() {
                                None
                            } else {
                                Some(tag.to_owned())
                            }
                        }
                    };
                }
                Tag::BlockQuote(kind) => {
                    blockquote_depth += 1;
                    seen_blockquote = true;
                    if alert_kind.is_none()
                        && let Some(k) = kind
                    {
                        alert_kind = Some(map_blockquote_kind(k));
                    }
                }
                Tag::List(start_number) => {
                    if let Some(parent) = item_stack.last_mut()
                        && !parent.emitted
                    {
                        list_items.push(ListItem {
                            depth: parent.depth,
                            ordered: parent.ordered,
                            number: parent.number,
                            checked: parent.checked,
                            spans: std::mem::take(&mut parent.spans),
                        });
                        parent.emitted = true;
                    }
                    let ordered = start_number.is_some();
                    if top_list_ordered.is_none() {
                        top_list_ordered = Some(ordered);
                    }
                    list_stack.push(ActiveList {
                        ordered,
                        next_number: start_number.unwrap_or(1),
                    });
                }
                Tag::Item => {
                    let depth = list_stack.len().saturating_sub(1);
                    let (ordered, number) = match list_stack.last_mut() {
                        Some(active) if active.ordered => {
                            let n = active.next_number;
                            active.next_number += 1;
                            (true, Some(n))
                        }
                        _ => (false, None),
                    };
                    item_stack.push(ActiveItem {
                        depth,
                        ordered,
                        number,
                        checked: None,
                        spans: Vec::new(),
                        emitted: false,
                    });
                }
                Tag::Table(alignments) => {
                    in_table = true;
                    table_alignments = alignments.into_iter().map(map_alignment).collect();
                }
                Tag::TableHead => {
                    in_table_head = true;
                }
                Tag::TableRow => {
                    current_row.clear();
                }
                Tag::TableCell => {
                    in_table_cell = true;
                    current_cell.clear();
                }
                Tag::Strong => style.bold = true,
                Tag::Emphasis => style.italic = true,
                Tag::Strikethrough => style.strikethrough = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    link_stack.push(dest_url.to_string());
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Paragraph => {
                    if blockquote_depth > 0 && !current_quote_para.is_empty() {
                        quote_paragraphs.push(std::mem::take(&mut current_quote_para));
                    }
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                }
                TagEnd::BlockQuote(_) => {
                    if !current_quote_para.is_empty() {
                        quote_paragraphs.push(std::mem::take(&mut current_quote_para));
                    }
                    blockquote_depth = blockquote_depth.saturating_sub(1);
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    if let Some(item) = item_stack.pop()
                        && (!item.emitted || !item.spans.is_empty())
                    {
                        list_items.push(ListItem {
                            depth: item.depth,
                            ordered: item.ordered,
                            number: item.number,
                            checked: item.checked,
                            spans: item.spans,
                        });
                    }
                }
                TagEnd::TableHead => {
                    in_table_head = false;
                }
                TagEnd::TableRow => {
                    if !in_table_head {
                        table_rows.push(std::mem::take(&mut current_row));
                    }
                }
                TagEnd::TableCell => {
                    in_table_cell = false;
                    let cell = std::mem::take(&mut current_cell);
                    if in_table_head {
                        table_headers.push(cell);
                    } else {
                        current_row.push(cell);
                    }
                }
                TagEnd::Strong => style.bold = false,
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strikethrough => style.strikethrough = false,
                TagEnd::Link | TagEnd::Image => {
                    link_stack.pop();
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    code_buf.push_str(&text);
                } else {
                    let span = TextSpan {
                        text: text.to_string(),
                        style,
                        link: link_stack.last().cloned(),
                    };
                    push_span(
                        span,
                        in_table_cell,
                        &mut current_cell,
                        &mut item_stack,
                        blockquote_depth,
                        &mut current_quote_para,
                        &mut loose_spans,
                    );
                }
            }
            Event::Code(code) => {
                let mut code_style = style;
                code_style.code = true;
                let span = TextSpan {
                    text: code.to_string(),
                    style: code_style,
                    link: link_stack.last().cloned(),
                };
                push_span(
                    span,
                    in_table_cell,
                    &mut current_cell,
                    &mut item_stack,
                    blockquote_depth,
                    &mut current_quote_para,
                    &mut loose_spans,
                );
            }
            Event::Html(raw) => {
                let text = raw.trim_end_matches(['\r', '\n']);
                if !text.is_empty() {
                    if !loose_spans.is_empty()
                        && !in_table_cell
                        && item_stack.is_empty()
                        && blockquote_depth == 0
                    {
                        merge_or_push(&mut loose_spans, TextSpan::plain("\n"));
                    }
                    let span = TextSpan::plain(text);
                    push_span(
                        span,
                        in_table_cell,
                        &mut current_cell,
                        &mut item_stack,
                        blockquote_depth,
                        &mut current_quote_para,
                        &mut loose_spans,
                    );
                }
            }
            Event::InlineHtml(raw) => {
                let text = raw.trim_end_matches(['\r', '\n']);
                if !text.is_empty() {
                    let span = TextSpan::plain(text);
                    push_span(
                        span,
                        in_table_cell,
                        &mut current_cell,
                        &mut item_stack,
                        blockquote_depth,
                        &mut current_quote_para,
                        &mut loose_spans,
                    );
                }
            }
            Event::SoftBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else {
                    let span = TextSpan {
                        text: String::from(" "),
                        style,
                        link: link_stack.last().cloned(),
                    };
                    push_span(
                        span,
                        in_table_cell,
                        &mut current_cell,
                        &mut item_stack,
                        blockquote_depth,
                        &mut current_quote_para,
                        &mut loose_spans,
                    );
                }
            }
            Event::HardBreak => {
                if in_code_block {
                    code_buf.push('\n');
                } else {
                    let span = TextSpan {
                        text: String::from("\n"),
                        style,
                        link: link_stack.last().cloned(),
                    };
                    push_span(
                        span,
                        in_table_cell,
                        &mut current_cell,
                        &mut item_stack,
                        blockquote_depth,
                        &mut current_quote_para,
                        &mut loose_spans,
                    );
                }
            }
            Event::Rule => {
                saw_rule = true;
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = item_stack.last_mut() {
                    item.checked = Some(checked);
                }
            }
            _ => {}
        }
    }

    if let Some(level) = heading_level {
        return ParsedBlock::Heading {
            level,
            spans: loose_spans,
        };
    }

    if !code_buf.is_empty()
        || code_lang.is_some()
        || slice.trim_start().starts_with("```")
        || slice.trim_start().starts_with("~~~")
    {
        if code_buf.ends_with('\n') {
            code_buf.pop();
        }
        return ParsedBlock::CodeBlock {
            language: code_lang,
            code: code_buf,
        };
    }

    if in_table {
        let col_count = table_headers.len().max(table_alignments.len());
        for row in &mut table_rows {
            while row.len() < col_count {
                row.push(Vec::new());
            }
        }
        return ParsedBlock::Table {
            alignments: table_alignments,
            headers: table_headers,
            rows: table_rows,
        };
    }

    if seen_blockquote {
        if !current_quote_para.is_empty() {
            quote_paragraphs.push(current_quote_para);
        }
        let detected = extract_github_alert(&mut quote_paragraphs);
        let alert = alert_kind.or(detected);
        return ParsedBlock::BlockQuote {
            alert,
            paragraphs: quote_paragraphs,
        };
    }

    if let Some(ordered) = top_list_ordered {
        return ParsedBlock::List {
            ordered,
            items: list_items,
        };
    }

    if saw_rule {
        return ParsedBlock::ThematicBreak;
    }

    ParsedBlock::Paragraph { spans: loose_spans }
}

fn push_span(
    span: TextSpan,
    in_table_cell: bool,
    current_cell: &mut Vec<TextSpan>,
    item_stack: &mut [ActiveItem],
    blockquote_depth: usize,
    current_quote_para: &mut Vec<TextSpan>,
    loose_spans: &mut Vec<TextSpan>,
) {
    if in_table_cell {
        merge_or_push(current_cell, span);
    } else if let Some(item) = item_stack.last_mut() {
        merge_or_push(&mut item.spans, span);
    } else if blockquote_depth > 0 {
        merge_or_push(current_quote_para, span);
    } else {
        merge_or_push(loose_spans, span);
    }
}

fn merge_or_push(target: &mut Vec<TextSpan>, span: TextSpan) {
    if let Some(last) = target.last_mut()
        && last.style == span.style
        && last.link == span.link
    {
        last.text.push_str(&span.text);
        return;
    }
    target.push(span);
}

fn extract_github_alert(paragraphs: &mut Vec<Vec<TextSpan>>) -> Option<AlertKind> {
    let first_para = paragraphs.first_mut()?;
    let first_span = first_para.first_mut()?;
    let trimmed = first_span.text.trim_start();

    let markers = [
        ("[!NOTE]", AlertKind::Note),
        ("[!TIP]", AlertKind::Tip),
        ("[!IMPORTANT]", AlertKind::Important),
        ("[!WARNING]", AlertKind::Warning),
        ("[!CAUTION]", AlertKind::Caution),
    ];

    for (marker, kind) in markers {
        // UTF-8 panic-proof prefix check: inspect bytes, never slice `&str` directly.
        if let Some(prefix) = trimmed.as_bytes().get(..marker.len())
            && prefix.eq_ignore_ascii_case(marker.as_bytes())
        {
            let remainder = trimmed
                .get(marker.len()..)
                .unwrap_or("")
                .trim_start_matches([' ', '\t', '\r', '\n']);
            first_span.text = remainder.to_owned();
            if first_span.text.is_empty() {
                first_para.remove(0);
            }
            if let Some(next_span) = first_para.first_mut() {
                let cleaned = next_span.text.trim_start_matches([' ', '\t', '\r', '\n']);
                next_span.text = cleaned.to_owned();
                if next_span.text.is_empty() {
                    first_para.remove(0);
                }
            }
            if first_para.is_empty() {
                paragraphs.remove(0);
            }
            return Some(kind);
        }
    }
    None
}

fn heading_level_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn map_alignment(alignment: Alignment) -> TableAlignment {
    match alignment {
        Alignment::None => TableAlignment::None,
        Alignment::Left => TableAlignment::Left,
        Alignment::Center => TableAlignment::Center,
        Alignment::Right => TableAlignment::Right,
    }
}

fn map_blockquote_kind(kind: BlockQuoteKind) -> AlertKind {
    match kind {
        BlockQuoteKind::Note => AlertKind::Note,
        BlockQuoteKind::Tip => AlertKind::Tip,
        BlockQuoteKind::Important => AlertKind::Important,
        BlockQuoteKind::Warning => AlertKind::Warning,
        BlockQuoteKind::Caution => AlertKind::Caution,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spanish_blockquote_with_em_dash_without_panicking() {
        let block = parse_block("> **Ronda 2 — Evaluación de Finalistas**\n> Diseño en Wayland.");
        match block {
            ParsedBlock::BlockQuote { alert, paragraphs } => {
                assert_eq!(alert, None);
                assert!(!paragraphs.is_empty());
            }
            other => panic!("expected BlockQuote, got {other:?}"),
        }
    }

    #[test]
    fn parses_github_alerts_and_copy_text() {
        let block = parse_block("> [!WARNING]\n> Watch out for truncation.");
        match &block {
            ParsedBlock::BlockQuote { alert, paragraphs } => {
                assert_eq!(*alert, Some(AlertKind::Warning));
                assert_eq!(paragraphs.len(), 1);
                assert_eq!(paragraphs[0][0].text, "Watch out for truncation.");
            }
            other => panic!("expected BlockQuote, got {other:?}"),
        }
        assert_eq!(
            plain_text_for_copy(&block),
            "[WARNING]\nWatch out for truncation."
        );
    }

    #[test]
    fn plain_text_for_code_block_strips_fences() {
        let block = parse_block("```rust\nlet x = 1;\n\nlet y = 2;\n```\n");
        assert_eq!(plain_text_for_copy(&block), "let x = 1;\n\nlet y = 2;");
    }
}
