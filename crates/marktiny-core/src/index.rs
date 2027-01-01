//! State-aware single-pass byte-offset block indexer and TOC extractor.

use std::ops::Range;
use std::path::Path;

use crate::error::CoreError;
use crate::source::DocumentSource;

/// Coarse structural classification assigned during the single-pass byte-offset scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkKind {
    /// ATX heading (`#` through `######`).
    Heading(u8),
    /// Backtick or tilde fenced code block.
    CodeFence,
    /// GitHub Flavored Markdown pipe table.
    Table,
    /// Contiguous blockquote (including GitHub alert callouts).
    BlockQuote,
    /// Contiguous bullet, task, or ordered list.
    List,
    /// Thematic break (`---`, `***`, `___`).
    ThematicBreak,
    /// Paragraph, raw HTML, or other prose block.
    Paragraph,
}

/// Indexed metadata for a single top-level Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEntry {
    /// Byte range within the backing [`DocumentSource`].
    pub byte_range: Range<usize>,
    /// Coarse structural classification of the block.
    pub kind: ChunkKind,
    /// Heading depth (`1..=6`) if this block is a heading.
    pub heading_level: Option<u8>,
    /// Normalized heading text if this block is a heading.
    pub heading_text: Option<String>,
}

/// Entry in the extracted document Table of Contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocItem {
    /// Index into [`DocumentIndex::blocks`].
    pub block_index: usize,
    /// Heading depth (`1..=6`).
    pub level: u8,
    /// Display title of the heading.
    pub title: String,
}

/// Single-pass byte-offset index over a [`DocumentSource`].
#[derive(Debug, Clone)]
pub struct DocumentIndex {
    source: DocumentSource,
    blocks: Vec<BlockEntry>,
    toc: Vec<TocItem>,
}

impl DocumentIndex {
    /// Reads, validates, and indexes a Markdown file from disk in a single pass.
    pub fn from_path(path: &Path) -> Result<Self, CoreError> {
        let source = DocumentSource::from_path(path)?;
        Ok(Self::from_source(source))
    }

    /// Validates and indexes an in-memory Markdown byte vector in a single pass.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, CoreError> {
        let source = DocumentSource::from_bytes(bytes)?;
        Ok(Self::from_source(source))
    }

    /// Builds a block index and TOC over an already validated [`DocumentSource`].
    #[must_use]
    pub fn from_source(source: DocumentSource) -> Self {
        let (blocks, toc) = scan_blocks(source.as_bytes());
        Self {
            source,
            blocks,
            toc,
        }
    }

    /// Returns a reference to the underlying [`DocumentSource`].
    #[must_use]
    pub fn source(&self) -> &DocumentSource {
        &self.source
    }

    /// Returns all indexed top-level blocks.
    #[must_use]
    pub fn blocks(&self) -> &[BlockEntry] {
        &self.blocks
    }

    /// Returns metadata for a single block by index.
    #[must_use]
    pub fn block(&self, index: usize) -> Option<&BlockEntry> {
        self.blocks.get(index)
    }

    /// Returns the total number of indexed top-level blocks.
    #[must_use]
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// Returns all extracted Table of Contents items (sorted ascending by `block_index`).
    #[must_use]
    pub fn toc(&self) -> &[TocItem] {
        &self.toc
    }

    /// Returns the total byte length of the document.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.source.len()
    }

    /// Returns `true` if no blocks were indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Returns the UTF-8 source slice for `block_index` in O(1) relative to document size.
    #[must_use]
    pub fn slice_str(&self, block_index: usize) -> Option<&str> {
        let entry = self.blocks.get(block_index)?;
        self.source.slice_str(entry.byte_range.clone())
    }

    /// Returns the raw byte slice for `block_index`.
    #[must_use]
    pub fn slice_bytes(&self, block_index: usize) -> Option<&[u8]> {
        let entry = self.blocks.get(block_index)?;
        self.source.slice_bytes(entry.byte_range.clone())
    }

    /// Computes block indices whose bytes changed between `self` and `newer` for incremental live-reload.
    #[must_use]
    pub fn diff_changed_blocks(&self, newer: &Self) -> Vec<u32> {
        let max_len = self.blocks.len().max(newer.blocks.len());
        let mut changed = Vec::new();
        for idx in 0..max_len {
            if self.slice_bytes(idx) != newer.slice_bytes(idx)
                && let Ok(i32_idx) = u32::try_from(idx)
            {
                changed.push(i32_idx);
            }
        }
        changed
    }
}

/// Computes the active Table of Contents index for `block_index` in `O(log H)` time.
///
/// Returns the index `i` of the last TOC item whose `block_index <= current_block_index`,
/// or `None` if `toc` is empty or `current_block_index` precedes the first heading.
#[must_use]
pub fn active_toc_index(toc: &[TocItem], current_block_index: usize) -> Option<usize> {
    if toc.is_empty() {
        return None;
    }
    let pos = toc.partition_point(|item| item.block_index <= current_block_index);
    pos.checked_sub(1)
}

enum ScanState {
    Idle,
    InFence {
        fence_char: u8,
        fence_len: usize,
        start: usize,
    },
    InBlock {
        kind: ChunkKind,
        start: usize,
        end: usize,
    },
}

fn scan_blocks(bytes: &[u8]) -> (Vec<BlockEntry>, Vec<TocItem>) {
    let mut blocks = Vec::new();
    let mut toc = Vec::new();
    let mut state = ScanState::Idle;
    let mut offset = 0;

    while offset < bytes.len() {
        let line_end = find_line_end(bytes, offset);
        let content = trim_line_ending(bytes.get(offset..line_end).unwrap_or(&[]));

        match state {
            ScanState::InFence {
                fence_char,
                fence_len,
                start,
            } => {
                if is_closing_fence(content, fence_char, fence_len) {
                    blocks.push(BlockEntry {
                        byte_range: start..line_end,
                        kind: ChunkKind::CodeFence,
                        heading_level: None,
                        heading_text: None,
                    });
                    state = ScanState::Idle;
                }
                offset = line_end;
                continue;
            }
            ScanState::Idle | ScanState::InBlock { .. } => {}
        }

        if is_blank(content) {
            flush_block(&mut state, &mut blocks);
            offset = line_end;
            continue;
        }

        if let Some((fence_char, fence_len)) = detect_opening_fence(content) {
            flush_block(&mut state, &mut blocks);
            state = ScanState::InFence {
                fence_char,
                fence_len,
                start: offset,
            };
            offset = line_end;
            continue;
        }

        if let Some((level, title)) = parse_atx_heading(content) {
            flush_block(&mut state, &mut blocks);
            let block_index = blocks.len();
            if !title.is_empty() {
                toc.push(TocItem {
                    block_index,
                    level,
                    title: title.clone(),
                });
            }
            blocks.push(BlockEntry {
                byte_range: offset..line_end,
                kind: ChunkKind::Heading(level),
                heading_level: Some(level),
                heading_text: Some(title),
            });
            offset = line_end;
            continue;
        }

        if let Some(break_char) = detect_thematic_break(content) {
            let is_setext_underline = break_char == b'-'
                && matches!(
                    state,
                    ScanState::InBlock {
                        kind: ChunkKind::Paragraph,
                        ..
                    }
                );
            if !is_setext_underline {
                flush_block(&mut state, &mut blocks);
                blocks.push(BlockEntry {
                    byte_range: offset..line_end,
                    kind: ChunkKind::ThematicBreak,
                    heading_level: None,
                    heading_text: None,
                });
                offset = line_end;
                continue;
            }
        }

        if is_blockquote_line(content) {
            match &mut state {
                ScanState::InBlock {
                    kind: ChunkKind::BlockQuote,
                    end,
                    ..
                } => {
                    *end = line_end;
                }
                _ => {
                    flush_block(&mut state, &mut blocks);
                    state = ScanState::InBlock {
                        kind: ChunkKind::BlockQuote,
                        start: offset,
                        end: line_end,
                    };
                }
            }
            offset = line_end;
            continue;
        }

        let in_table = matches!(
            state,
            ScanState::InBlock {
                kind: ChunkKind::Table,
                ..
            }
        );
        if in_table && content.contains(&b'|') {
            if let ScanState::InBlock { end, .. } = &mut state {
                *end = line_end;
            }
            offset = line_end;
            continue;
        }

        let next_content = peek_next_line(bytes, line_end);
        if starts_gfm_table(content, next_content) {
            flush_block(&mut state, &mut blocks);
            state = ScanState::InBlock {
                kind: ChunkKind::Table,
                start: offset,
                end: line_end,
            };
            offset = line_end;
            continue;
        }

        let in_list = matches!(
            state,
            ScanState::InBlock {
                kind: ChunkKind::List,
                ..
            }
        );
        if is_list_item_start(content, in_list) {
            match &mut state {
                ScanState::InBlock {
                    kind: ChunkKind::List,
                    end,
                    ..
                } => {
                    *end = line_end;
                }
                _ => {
                    flush_block(&mut state, &mut blocks);
                    state = ScanState::InBlock {
                        kind: ChunkKind::List,
                        start: offset,
                        end: line_end,
                    };
                }
            }
            offset = line_end;
            continue;
        }

        match &mut state {
            ScanState::InBlock {
                kind: ChunkKind::List,
                end,
                ..
            } if leading_indent(content) >= 2 => {
                *end = line_end;
            }
            ScanState::InBlock {
                kind: ChunkKind::BlockQuote,
                end,
                ..
            } => {
                *end = line_end;
            }
            ScanState::InBlock {
                kind: ChunkKind::Paragraph,
                end,
                ..
            } => {
                *end = line_end;
            }
            _ => {
                flush_block(&mut state, &mut blocks);
                state = ScanState::InBlock {
                    kind: ChunkKind::Paragraph,
                    start: offset,
                    end: line_end,
                };
            }
        }

        offset = line_end;
    }

    match state {
        ScanState::Idle => {}
        ScanState::InFence { start, .. } => {
            blocks.push(BlockEntry {
                byte_range: start..bytes.len(),
                kind: ChunkKind::CodeFence,
                heading_level: None,
                heading_text: None,
            });
        }
        ScanState::InBlock { kind, start, end } => {
            blocks.push(BlockEntry {
                byte_range: start..end,
                kind,
                heading_level: None,
                heading_text: None,
            });
        }
    }

    (blocks, toc)
}

fn flush_block(state: &mut ScanState, blocks: &mut Vec<BlockEntry>) {
    if let ScanState::InBlock { kind, start, end } = std::mem::replace(state, ScanState::Idle) {
        blocks.push(BlockEntry {
            byte_range: start..end,
            kind,
            heading_level: None,
            heading_text: None,
        });
    }
}

fn find_line_end(bytes: &[u8], offset: usize) -> usize {
    let slice = bytes.get(offset..).unwrap_or(&[]);
    match slice.iter().position(|&b| b == b'\n') {
        Some(rel) => offset + rel + 1,
        None => bytes.len(),
    }
}

fn trim_line_ending(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn peek_next_line(bytes: &[u8], next_offset: usize) -> Option<&[u8]> {
    if next_offset >= bytes.len() {
        return None;
    }
    let next_end = find_line_end(bytes, next_offset);
    Some(trim_line_ending(bytes.get(next_offset..next_end)?))
}

fn is_blank(line: &[u8]) -> bool {
    line.iter().all(|&b| b == b' ' || b == b'\t')
}

fn leading_spaces_up_to_three(line: &[u8]) -> Option<&[u8]> {
    let spaces = line.iter().take_while(|&&b| b == b' ').count();
    if spaces <= 3 {
        line.get(spaces..)
    } else {
        None
    }
}

fn leading_indent(line: &[u8]) -> usize {
    let mut cols = 0;
    for &b in line {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4,
            _ => break,
        }
    }
    cols
}

fn detect_opening_fence(line: &[u8]) -> Option<(u8, usize)> {
    let rest = leading_spaces_up_to_three(line)?;
    let &first = rest.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let fence_len = rest.iter().take_while(|&&b| b == first).count();
    if fence_len < 3 {
        return None;
    }
    let info = rest.get(fence_len..)?;
    if first == b'`' && info.contains(&b'`') {
        return None;
    }
    Some((first, fence_len))
}

fn is_closing_fence(line: &[u8], fence_char: u8, min_len: usize) -> bool {
    let Some(rest) = leading_spaces_up_to_three(line) else {
        return false;
    };
    let count = rest.iter().take_while(|&&b| b == fence_char).count();
    if count < min_len {
        return false;
    }
    rest.get(count..)
        .is_some_and(|tail| tail.iter().all(|&b| b == b' ' || b == b'\t'))
}

fn parse_atx_heading(line: &[u8]) -> Option<(u8, String)> {
    let rest = leading_spaces_up_to_three(line)?;
    let hashes = rest.iter().take_while(|&&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after_hashes = rest.get(hashes..)?;
    match after_hashes.first() {
        None | Some(b' ') | Some(b'\t') => {}
        _ => return None,
    }

    let raw_title = std::str::from_utf8(after_hashes).ok()?.trim();
    let without_closing = strip_closing_hashes(raw_title);
    let normalized = strip_heading_attributes(without_closing).trim();
    let level = u8::try_from(hashes).ok()?;
    Some((level, normalized.to_owned()))
}

fn strip_closing_hashes(title: &str) -> &str {
    let trimmed = title.trim_end_matches([' ', '\t']);
    let without_hashes = trimmed.trim_end_matches('#');
    if without_hashes.len() == trimmed.len() {
        return trimmed;
    }
    if without_hashes.is_empty() || without_hashes.ends_with(' ') || without_hashes.ends_with('\t')
    {
        without_hashes.trim_end_matches([' ', '\t'])
    } else {
        trimmed
    }
}

fn strip_heading_attributes(title: &str) -> &str {
    if let Some(open) = title.rfind(" {")
        && title.ends_with('}')
        && let Some(prefix) = title.get(..open)
    {
        return prefix;
    }
    title
}

fn detect_thematic_break(line: &[u8]) -> Option<u8> {
    let rest = leading_spaces_up_to_three(line)?;
    let &first = rest.first()?;
    if first != b'-' && first != b'*' && first != b'_' {
        return None;
    }
    let mut count = 0usize;
    for &b in rest {
        if b == first {
            count += 1;
        } else if b != b' ' && b != b'\t' {
            return None;
        }
    }
    if count >= 3 { Some(first) } else { None }
}

fn is_blockquote_line(line: &[u8]) -> bool {
    leading_spaces_up_to_three(line).is_some_and(|rest| rest.starts_with(b">"))
}

fn starts_gfm_table(line: &[u8], next_line: Option<&[u8]>) -> bool {
    if !line.contains(&b'|') {
        return false;
    }
    next_line.is_some_and(is_table_delimiter_row)
}

fn is_table_delimiter_row(line: &[u8]) -> bool {
    let trimmed = trim_ascii_whitespace(line);
    if trimmed.is_empty() || !trimmed.contains(&b'-') {
        return false;
    }
    if !trimmed
        .iter()
        .all(|&b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
    {
        return false;
    }
    let mut saw_cell = false;
    for part in trimmed.split(|&b| b == b'|') {
        let cell = trim_ascii_whitespace(part);
        if cell.is_empty() {
            continue;
        }
        let inner = cell.strip_prefix(b":").unwrap_or(cell);
        let inner = inner.strip_suffix(b":").unwrap_or(inner);
        if inner.is_empty() || !inner.iter().all(|&b| b == b'-') {
            return false;
        }
        saw_cell = true;
    }
    saw_cell && (trimmed.contains(&b'|') || trimmed.len() >= 3)
}

fn trim_ascii_whitespace(mut slice: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = slice.split_first() {
        if first == b' ' || first == b'\t' {
            slice = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = slice.split_last() {
        if last == b' ' || last == b'\t' {
            slice = rest;
        } else {
            break;
        }
    }
    slice
}

fn is_list_item_start(line: &[u8], allow_deep_indent: bool) -> bool {
    let rest = if allow_deep_indent {
        let idx = line
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        line.get(idx..).unwrap_or(&[])
    } else {
        match leading_spaces_up_to_three(line) {
            Some(r) => r,
            None => return false,
        }
    };

    let Some(&first) = rest.first() else {
        return false;
    };

    if matches!(first, b'-' | b'*' | b'+') {
        return rest.len() == 1 || matches!(rest.get(1), Some(b' ' | b'\t'));
    }

    let digits = rest.iter().take_while(|&&b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && matches!(rest.get(digits), Some(b'.' | b')')) {
        let after = digits + 1;
        return rest.len() == after || matches!(rest.get(after), Some(b' ' | b'\t'));
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_produces_zero_blocks() -> Result<(), Box<dyn std::error::Error>> {
        let idx = DocumentIndex::from_bytes(Vec::new())?;
        assert!(idx.is_empty());
        assert_eq!(idx.block_count(), 0);
        assert!(idx.toc().is_empty());
        assert!(idx.slice_str(0).is_none());
        assert_eq!(active_toc_index(idx.toc(), 0), None);
        Ok(())
    }

    #[test]
    fn fenced_code_with_blank_lines_stays_single_block() -> Result<(), Box<dyn std::error::Error>> {
        let src = "```rust\nfn main() {\n\n    println!(\"hi\");\n\n}\n```\n";
        let idx = DocumentIndex::from_bytes(src.as_bytes().to_vec())?;
        assert_eq!(idx.block_count(), 1);
        assert_eq!(idx.block(0).map(|b| b.kind), Some(ChunkKind::CodeFence));
        assert_eq!(idx.slice_str(0), Some(src));
        Ok(())
    }

    #[test]
    fn consecutive_tilde_and_backtick_fences_split_cleanly()
    -> Result<(), Box<dyn std::error::Error>> {
        let src = "~~~text\nline 1\n\nline 3\n~~~\n```\nsecond\n```\n";
        let idx = DocumentIndex::from_bytes(src.as_bytes().to_vec())?;
        assert_eq!(idx.block_count(), 2);
        assert_eq!(idx.block(0).map(|b| b.kind), Some(ChunkKind::CodeFence));
        assert_eq!(idx.block(1).map(|b| b.kind), Some(ChunkKind::CodeFence));
        Ok(())
    }

    #[test]
    fn active_toc_binary_search_tracks_current_section() -> Result<(), Box<dyn std::error::Error>> {
        let src = "Intro para\n\n# One\n\nBody 1\n\n## Two\n\nBody 2\n\n### Three\n";
        let idx = DocumentIndex::from_bytes(src.as_bytes().to_vec())?;
        let toc = idx.toc();
        assert_eq!(toc.len(), 3);
        assert_eq!(active_toc_index(toc, 0), None);
        assert_eq!(active_toc_index(toc, toc[0].block_index), Some(0));
        assert_eq!(active_toc_index(toc, toc[0].block_index + 1), Some(0));
        assert_eq!(active_toc_index(toc, toc[1].block_index), Some(1));
        assert_eq!(active_toc_index(toc, toc[2].block_index + 10), Some(2));
        Ok(())
    }
}
