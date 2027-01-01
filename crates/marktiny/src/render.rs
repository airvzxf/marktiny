//! Streaming O(1)-memory ANSI TrueColor + OSC-8 Markdown renderer for Linux terminals.

use std::io::{self, Write};

use marktiny_core::{
    AlertKind, BreezePalette, DocumentIndex, ParsedBlock, Rgb, TableAlignment, TextSpan,
    parse_block,
};

const ANSI_RESET: &str = "\x1b[0m";

/// Streams an entire [`DocumentIndex`] block-by-block to `out` in O(1) memory.
pub fn render_document<W: Write>(
    index: &DocumentIndex,
    out: &mut W,
    width: usize,
    use_ansi: bool,
    palette: &BreezePalette,
) -> io::Result<()> {
    for block_idx in 0..index.block_count() {
        let Some(slice) = index.slice_str(block_idx) else {
            continue;
        };
        let block = parse_block(slice);
        if block_idx > 0 {
            writeln!(out)?;
        }
        render_block(&block, out, width, use_ansi, palette)?;
    }
    Ok(())
}

/// Renders a single [`ParsedBlock`] to `out`.
pub fn render_block<W: Write>(
    block: &ParsedBlock,
    out: &mut W,
    width: usize,
    use_ansi: bool,
    palette: &BreezePalette,
) -> io::Result<()> {
    match block {
        ParsedBlock::Heading { level, spans } => {
            let hashes = "#".repeat(usize::from((*level).clamp(1, 6)));
            let title = format_spans(spans, use_ansi, palette, true);
            if use_ansi {
                let fg = if *level <= 2 {
                    palette.accent
                } else {
                    palette.fg_primary
                };
                writeln!(out, "{}\x1b[1m{hashes} {title}{ANSI_RESET}", ansi_fg(fg))?;
            } else {
                writeln!(out, "{hashes} {title}")?;
            }
            if *level <= 2 {
                let rule_char = if *level == 1 { '═' } else { '─' };
                let rule = rule_char.to_string().repeat(width.min(60));
                if use_ansi {
                    writeln!(out, "{}{rule}{ANSI_RESET}", ansi_fg(palette.border))?;
                } else {
                    writeln!(out, "{rule}")?;
                }
            }
        }
        ParsedBlock::Paragraph { spans } => {
            write_wrapped_spans(spans, out, width, "", use_ansi, palette)?;
        }
        ParsedBlock::CodeBlock { language, code } => {
            let lang = language.as_deref().unwrap_or("text");
            let bar_len = width.saturating_sub(lang.chars().count() + 4).max(8);
            let top = format!("╭─ {lang} {}", "─".repeat(bar_len));
            let bottom = format!("╰{}", "─".repeat(width.saturating_sub(1).max(10)));
            if use_ansi {
                writeln!(out, "{}{top}{ANSI_RESET}", ansi_fg(palette.border))?;
                for line in code.strip_suffix('\n').unwrap_or(code).split('\n') {
                    writeln!(
                        out,
                        "{}│{} {}{line}{ANSI_RESET}",
                        ansi_fg(palette.border),
                        ANSI_RESET,
                        ansi_fg(palette.fg_primary)
                    )?;
                }
                writeln!(out, "{}{bottom}{ANSI_RESET}", ansi_fg(palette.border))?;
            } else {
                writeln!(out, "{top}")?;
                for line in code.strip_suffix('\n').unwrap_or(code).split('\n') {
                    writeln!(out, "│ {line}")?;
                }
                writeln!(out, "{bottom}")?;
            }
        }
        ParsedBlock::BlockQuote { alert, paragraphs } => {
            let accent = alert.map_or(palette.accent, |k| palette.alert_color(k));
            let prefix = if use_ansi {
                format!("{}┃{ANSI_RESET} ", ansi_fg(accent))
            } else {
                String::from("┃ ")
            };
            if let Some(kind) = alert {
                let badge = alert_label(*kind);
                if use_ansi {
                    writeln!(
                        out,
                        "{prefix}{}\x1b[1m[{badge}]{ANSI_RESET}",
                        ansi_fg(accent)
                    )?;
                } else {
                    writeln!(out, "{prefix}[{badge}]")?;
                }
            }
            for (idx, para) in paragraphs.iter().enumerate() {
                if idx > 0 {
                    writeln!(out, "{prefix}")?;
                }
                write_wrapped_spans(
                    para,
                    out,
                    width.saturating_sub(2).max(20),
                    &prefix,
                    use_ansi,
                    palette,
                )?;
            }
        }
        ParsedBlock::List { items, .. } => {
            for item in items {
                let indent = "  ".repeat(item.depth.min(6));
                let marker = if let Some(checked) = item.checked {
                    if checked {
                        String::from("[x]")
                    } else {
                        String::from("[ ]")
                    }
                } else if let Some(n) = item.number {
                    format!("{n}.")
                } else {
                    String::from("•")
                };
                let styled_marker = if use_ansi {
                    format!("{}{marker}{ANSI_RESET}", ansi_fg(palette.accent))
                } else {
                    marker
                };
                let text = format_spans(&item.spans, use_ansi, palette, false);
                writeln!(out, "{indent}{styled_marker} {text}")?;
            }
        }
        ParsedBlock::Table {
            alignments,
            headers,
            rows,
        } => {
            render_table(alignments, headers, rows, out, width, use_ansi, palette)?;
        }
        ParsedBlock::ThematicBreak => {
            let rule = "─".repeat(width.min(88));
            if use_ansi {
                writeln!(out, "{}{rule}{ANSI_RESET}", ansi_fg(palette.border))?;
            } else {
                writeln!(out, "{rule}")?;
            }
        }
    }
    Ok(())
}

struct RenderedCellLine {
    rendered: String,
    width: usize,
}

fn render_table<W: Write>(
    alignments: &[TableAlignment],
    headers: &[Vec<TextSpan>],
    rows: &[Vec<Vec<TextSpan>>],
    out: &mut W,
    max_width: usize,
    use_ansi: bool,
    palette: &BreezePalette,
) -> io::Result<()> {
    let num_cols = headers
        .len()
        .max(alignments.len())
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);

    let widths = compute_table_col_widths(num_cols, headers, rows, max_width);

    let wrapped_headers: Vec<Vec<RenderedCellLine>> = (0..num_cols)
        .map(|c| {
            let col_w = widths.get(c).copied().unwrap_or(2);
            let spans = headers.get(c).map_or(&[][..], Vec::as_slice);
            wrap_cell_spans(spans, col_w, use_ansi, palette, true)
        })
        .collect();

    let wrapped_rows: Vec<Vec<Vec<RenderedCellLine>>> = rows
        .iter()
        .map(|row| {
            (0..num_cols)
                .map(|c| {
                    let col_w = widths.get(c).copied().unwrap_or(2);
                    let spans = row.get(c).map_or(&[][..], Vec::as_slice);
                    wrap_cell_spans(spans, col_w, use_ansi, palette, false)
                })
                .collect()
        })
        .collect();

    let any_multiline_body = wrapped_rows
        .iter()
        .any(|row| row.iter().any(|cell_lines| cell_lines.len() > 1));

    let draw_border = |out: &mut W, left: char, mid: char, right: char| -> io::Result<()> {
        if use_ansi {
            write!(out, "{}", ansi_fg(palette.border))?;
        }
        write!(out, "{left}")?;
        for (i, &w) in widths.iter().enumerate() {
            if i > 0 {
                write!(out, "{mid}")?;
            }
            for _ in 0..(w + 2) {
                write!(out, "─")?;
            }
        }
        writeln!(out, "{right}{}", if use_ansi { ANSI_RESET } else { "" })
    };

    draw_border(out, '┌', '┬', '┐')?;
    write_table_row(
        &wrapped_headers,
        &widths,
        alignments,
        out,
        use_ansi,
        palette,
    )?;
    draw_border(out, '├', '┼', '┤')?;
    for (row_idx, row) in wrapped_rows.iter().enumerate() {
        if any_multiline_body && row_idx > 0 {
            draw_border(out, '├', '┼', '┤')?;
        }
        write_table_row(row, &widths, alignments, out, use_ansi, palette)?;
    }
    draw_border(out, '└', '┴', '┘')?;
    Ok(())
}

fn cell_visible_text(spans: &[TextSpan]) -> String {
    let mut out = String::new();
    for span in spans {
        if !span.text.is_empty() {
            out.push_str(&span.text);
        } else if let Some(ref url) = span.link {
            out.push_str(url);
        }
    }
    out
}

fn compute_table_col_widths(
    num_cols: usize,
    headers: &[Vec<TextSpan>],
    rows: &[Vec<Vec<TextSpan>>],
    max_width: usize,
) -> Vec<usize> {
    let mut natural_w = vec![2usize; num_cols];
    let mut hdr_word_w = vec![2usize; num_cols];

    for c in 0..num_cols {
        if let Some(spans) = headers.get(c) {
            let text = cell_visible_text(spans);
            for line in text.split('\n') {
                let lw = str_display_width(line);
                if let Some(slot) = natural_w.get_mut(c) {
                    *slot = (*slot).max(lw);
                }
            }
            for word in text.split_whitespace() {
                let ww = str_display_width(word);
                if let Some(slot) = hdr_word_w.get_mut(c) {
                    *slot = (*slot).max(ww);
                }
            }
        }
    }

    for row in rows {
        for c in 0..num_cols {
            if let Some(spans) = row.get(c) {
                let text = cell_visible_text(spans);
                for line in text.split('\n') {
                    let lw = str_display_width(line);
                    if let Some(slot) = natural_w.get_mut(c) {
                        *slot = (*slot).max(lw);
                    }
                }
            }
        }
    }

    let overhead = num_cols * 3 + 1;
    let total_natural: usize = natural_w.iter().sum::<usize>() + overhead;
    if total_natural <= max_width {
        return natural_w;
    }

    let avail = max_width.saturating_sub(overhead);
    if avail <= num_cols * 2 {
        return vec![2usize; num_cols];
    }

    let ideal_floor: Vec<usize> = (0..num_cols)
        .map(|c| {
            let nat = natural_w.get(c).copied().unwrap_or(2);
            let hw = hdr_word_w.get(c).copied().unwrap_or(2);
            if nat <= 5 {
                nat
            } else {
                hw.clamp(4, 8).min(nat)
            }
        })
        .collect();

    let sum_ideal: usize = ideal_floor.iter().sum();
    let mut widths = if sum_ideal <= avail {
        ideal_floor
    } else {
        let mut base: Vec<usize> = natural_w.iter().map(|&n| n.min(2)).collect();
        let mut budget = avail.saturating_sub(base.iter().sum::<usize>());
        let mut order: Vec<usize> = (0..num_cols).collect();
        order.sort_by_key(|&c| ideal_floor.get(c).copied().unwrap_or(2));
        while budget > 0 {
            let mut progressed = false;
            for &c in &order {
                if budget == 0 {
                    break;
                }
                let target = ideal_floor.get(c).copied().unwrap_or(2);
                if let Some(w) = base.get_mut(c)
                    && *w < target
                {
                    *w += 1;
                    budget -= 1;
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        base
    };

    let mut rem = avail.saturating_sub(widths.iter().sum::<usize>());
    for _ in 0..4 {
        if rem == 0 {
            break;
        }
        let weight_sum: f64 = (0..num_cols)
            .map(|c| {
                let nat = natural_w.get(c).copied().unwrap_or(2);
                let cur = widths.get(c).copied().unwrap_or(2);
                if nat > cur {
                    ((nat - cur) as f64).sqrt()
                } else {
                    0.0
                }
            })
            .sum();
        if weight_sum <= 0.0 {
            break;
        }
        let snapshot_rem = rem;
        let mut distributed = 0usize;
        for c in 0..num_cols {
            let nat = natural_w.get(c).copied().unwrap_or(2);
            let cur = widths.get(c).copied().unwrap_or(2);
            if nat <= cur {
                continue;
            }
            let deficit = nat - cur;
            let share =
                (((snapshot_rem as f64) * (deficit as f64).sqrt()) / weight_sum).floor() as usize;
            let add = share.min(deficit).min(rem);
            if add > 0
                && let Some(slot) = widths.get_mut(c)
            {
                *slot += add;
                rem -= add;
                distributed += add;
            }
        }
        if distributed == 0 {
            break;
        }
    }

    while rem > 0 {
        let mut best: Option<(usize, usize)> = None;
        for c in 0..num_cols {
            let nat = natural_w.get(c).copied().unwrap_or(2);
            let cur = widths.get(c).copied().unwrap_or(2);
            if nat > cur {
                let deficit = nat - cur;
                if best.is_none_or(|(_, best_def)| deficit > best_def) {
                    best = Some((c, deficit));
                }
            }
        }
        let Some((idx, _)) = best else {
            break;
        };
        if let Some(slot) = widths.get_mut(idx) {
            *slot += 1;
            rem -= 1;
        } else {
            break;
        }
    }

    widths
}

fn wrap_cell_spans(
    spans: &[TextSpan],
    col_w: usize,
    use_ansi: bool,
    palette: &BreezePalette,
    is_header: bool,
) -> Vec<RenderedCellLine> {
    let max_w = col_w.max(1);
    let mut chars: Vec<(char, usize)> = Vec::new();
    for (idx, span) in spans.iter().enumerate() {
        let text = if !span.text.is_empty() {
            span.text.as_str()
        } else if let Some(ref url) = span.link {
            url.as_str()
        } else {
            ""
        };
        for ch in text.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\t' {
                chars.push((' ', idx));
            } else {
                chars.push((ch, idx));
            }
        }
    }

    let mut wrapped_lines: Vec<Vec<(char, Option<usize>)>> = Vec::new();

    for hard_line in chars.split(|&(ch, _)| ch == '\n') {
        let mut words: Vec<Vec<(char, usize)>> = Vec::new();
        let mut cur_word: Vec<(char, usize)> = Vec::new();
        for &(ch, idx) in hard_line {
            if ch.is_whitespace() {
                if !cur_word.is_empty() {
                    words.push(std::mem::take(&mut cur_word));
                }
            } else {
                cur_word.push((ch, idx));
            }
        }
        if !cur_word.is_empty() {
            words.push(cur_word);
        }

        if words.is_empty() {
            wrapped_lines.push(Vec::new());
            continue;
        }

        let mut line: Vec<(char, Option<usize>)> = Vec::new();
        let mut line_w = 0usize;

        for word in words {
            let word_w: usize = word.iter().map(|&(ch, _)| char_display_width(ch)).sum();
            if word_w <= max_w {
                if line.is_empty() {
                    for (ch, idx) in word {
                        line.push((ch, Some(idx)));
                    }
                    line_w = word_w;
                } else if line_w + 1 + word_w <= max_w {
                    let prev_span = line.last().and_then(|&(_, s)| s);
                    let next_span = word.first().map(|&(_, s)| s);
                    let space_span = if prev_span.is_some() && prev_span == next_span {
                        prev_span
                    } else {
                        None
                    };
                    line.push((' ', space_span));
                    for (ch, idx) in word {
                        line.push((ch, Some(idx)));
                    }
                    line_w += 1 + word_w;
                } else {
                    wrapped_lines.push(std::mem::take(&mut line));
                    for (ch, idx) in word {
                        line.push((ch, Some(idx)));
                    }
                    line_w = word_w;
                }
            } else {
                if !line.is_empty() {
                    wrapped_lines.push(std::mem::take(&mut line));
                    line_w = 0;
                }
                for (ch, idx) in word {
                    let cw = char_display_width(ch);
                    if !line.is_empty() && line_w + cw > max_w {
                        wrapped_lines.push(std::mem::take(&mut line));
                        line_w = 0;
                    }
                    line.push((ch, Some(idx)));
                    line_w += cw;
                }
            }
        }

        if !line.is_empty() {
            wrapped_lines.push(line);
        }
    }

    if wrapped_lines.is_empty() {
        return vec![RenderedCellLine {
            rendered: String::new(),
            width: 0,
        }];
    }

    wrapped_lines
        .into_iter()
        .map(|line_chars| {
            format_wrapped_cell_line(&line_chars, spans, use_ansi, palette, is_header)
        })
        .collect()
}

fn format_wrapped_cell_line(
    line_chars: &[(char, Option<usize>)],
    spans: &[TextSpan],
    use_ansi: bool,
    palette: &BreezePalette,
    is_header: bool,
) -> RenderedCellLine {
    let width: usize = line_chars
        .iter()
        .map(|&(ch, _)| char_display_width(ch))
        .sum();
    if !use_ansi {
        let rendered: String = line_chars.iter().map(|&(ch, _)| ch).collect();
        return RenderedCellLine { rendered, width };
    }

    let mut out = String::new();
    let mut i = 0usize;
    while i < line_chars.len() {
        let Some(&(_, run_span)) = line_chars.get(i) else {
            break;
        };
        let mut j = i + 1;
        while let Some(&(_, next_span)) = line_chars.get(j) {
            if next_span == run_span {
                j += 1;
            } else {
                break;
            }
        }

        let span_opt = run_span.and_then(|idx| spans.get(idx));
        let mut styled = false;
        let mut has_link = false;

        if is_header {
            out.push_str("\x1b[1m");
            styled = true;
        }
        if let Some(span) = span_opt {
            if let Some(ref url) = span.link
                && !url.is_empty()
            {
                out.push_str("\x1b]8;;");
                out.push_str(url);
                out.push_str("\x1b\\");
                out.push_str(&ansi_fg(palette.link));
                out.push_str("\x1b[4m");
                has_link = true;
                styled = true;
            }
            if span.style.bold && !is_header {
                out.push_str("\x1b[1m");
                styled = true;
            }
            if span.style.italic {
                out.push_str("\x1b[3m");
                styled = true;
            }
            if span.style.strikethrough {
                out.push_str("\x1b[9m");
                styled = true;
            }
            if span.style.code {
                out.push_str(&ansi_bg(palette.bg_code));
                out.push_str(&ansi_fg(palette.accent));
                styled = true;
            }
        }

        if let Some(slice) = line_chars.get(i..j) {
            for &(ch, _) in slice {
                out.push(ch);
            }
        }

        if has_link {
            out.push_str("\x1b]8;;\x1b\\");
        }
        if styled {
            out.push_str(ANSI_RESET);
        }
        i = j;
    }

    RenderedCellLine {
        rendered: out,
        width,
    }
}

fn write_table_row<W: Write>(
    wrapped_cols: &[Vec<RenderedCellLine>],
    widths: &[usize],
    alignments: &[TableAlignment],
    out: &mut W,
    use_ansi: bool,
    palette: &BreezePalette,
) -> io::Result<()> {
    let sep = if use_ansi {
        format!("{}│{ANSI_RESET}", ansi_fg(palette.border))
    } else {
        String::from("│")
    };
    let row_height = wrapped_cols.iter().map(Vec::len).max().unwrap_or(1).max(1);

    for line_idx in 0..row_height {
        write!(out, "{sep}")?;
        for (c, &col_w) in widths.iter().enumerate() {
            let line = wrapped_cols.get(c).and_then(|col| col.get(line_idx));
            let text = line.map_or("", |l| l.rendered.as_str());
            let vis_w = line.map_or(0, |l| l.width);
            let pad = col_w.saturating_sub(vis_w);
            let align = alignments.get(c).copied().unwrap_or(TableAlignment::None);
            let (left_pad, right_pad) = match align {
                TableAlignment::Right => (pad, 0),
                TableAlignment::Center => (pad / 2, pad - pad / 2),
                TableAlignment::None | TableAlignment::Left => (0, pad),
            };
            write!(out, " ")?;
            for _ in 0..left_pad {
                write!(out, " ")?;
            }
            write!(out, "{text}")?;
            for _ in 0..right_pad {
                write!(out, " ")?;
            }
            write!(out, " {sep}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

const fn char_display_width(ch: char) -> usize {
    match ch {
        '\0'..='\x1f'
        | '\x7f'
        | '\u{0300}'..='\u{036F}'
        | '\u{200B}'..='\u{200D}'
        | '\u{FE00}'..='\u{FE0F}' => 0,
        '\u{1100}'..='\u{115F}'
        | '\u{231A}'..='\u{231B}'
        | '\u{23E9}'..='\u{23F3}'
        | '\u{25FD}'..='\u{25FE}'
        | '\u{2600}'..='\u{27BF}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE10}'..='\u{FE6F}'
        | '\u{FF01}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{1F300}'..='\u{1FAFF}' => 2,
        _ => 1,
    }
}

fn str_display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

fn write_wrapped_spans<W: Write>(
    spans: &[TextSpan],
    out: &mut W,
    width: usize,
    prefix: &str,
    use_ansi: bool,
    palette: &BreezePalette,
) -> io::Result<()> {
    let plain = plain_concat(spans);
    if !use_ansi {
        for hard_line in plain.split('\n') {
            wrap_plain_line(hard_line, out, width, prefix)?;
        }
        return Ok(());
    }
    let formatted = format_spans(spans, true, palette, false);
    for line in formatted.split('\n') {
        writeln!(out, "{prefix}{line}")?;
    }
    Ok(())
}

fn wrap_plain_line<W: Write>(
    line: &str,
    out: &mut W,
    width: usize,
    prefix: &str,
) -> io::Result<()> {
    if line.is_empty() {
        writeln!(out, "{prefix}")?;
        return Ok(());
    }
    let mut current = String::new();
    let mut col = 0usize;
    for word in line.split_whitespace() {
        let wlen = word.chars().count();
        if col == 0 {
            if wlen <= width {
                current.push_str(word);
                col = wlen;
            } else {
                // Hard-wrap long unbroken tokens/URLs cleanly along char boundaries.
                for ch in word.chars() {
                    if col >= width {
                        writeln!(out, "{prefix}{current}")?;
                        current.clear();
                        col = 0;
                    }
                    current.push(ch);
                    col += 1;
                }
            }
        } else if col + 1 + wlen <= width {
            current.push(' ');
            current.push_str(word);
            col += 1 + wlen;
        } else {
            writeln!(out, "{prefix}{current}")?;
            current.clear();
            col = 0;
            if wlen <= width {
                current.push_str(word);
                col = wlen;
            } else {
                for ch in word.chars() {
                    if col >= width {
                        writeln!(out, "{prefix}{current}")?;
                        current.clear();
                        col = 0;
                    }
                    current.push(ch);
                    col += 1;
                }
            }
        }
    }
    if !current.is_empty() {
        writeln!(out, "{prefix}{current}")?;
    }
    Ok(())
}

fn format_spans(
    spans: &[TextSpan],
    use_ansi: bool,
    palette: &BreezePalette,
    suppress_bold_reset: bool,
) -> String {
    let mut out = String::new();
    for span in spans {
        if !use_ansi {
            out.push_str(&span.text);
            if let Some(ref url) = span.link
                && !url.is_empty()
                && !span.text.contains(url.as_str())
            {
                out.push_str(" (");
                out.push_str(url);
                out.push(')');
            }
            continue;
        }

        if let Some(ref url) = span.link {
            out.push_str("\x1b]8;;");
            out.push_str(url);
            out.push_str("\x1b\\");
            out.push_str(&ansi_fg(palette.link));
            out.push_str("\x1b[4m");
        }
        if span.style.bold {
            out.push_str("\x1b[1m");
        }
        if span.style.italic {
            out.push_str("\x1b[3m");
        }
        if span.style.strikethrough {
            out.push_str("\x1b[9m");
        }
        if span.style.code {
            out.push_str(&ansi_bg(palette.bg_code));
            out.push_str(&ansi_fg(palette.accent));
        }

        out.push_str(&span.text);

        if span.link.is_some() {
            out.push_str("\x1b]8;;\x1b\\");
        }
        if !suppress_bold_reset
            && (span.link.is_some()
                || span.style.bold
                || span.style.italic
                || span.style.strikethrough
                || span.style.code)
        {
            out.push_str(ANSI_RESET);
        }
    }
    out
}

fn plain_concat(spans: &[TextSpan]) -> String {
    let mut s = String::new();
    for span in spans {
        s.push_str(&span.text);
        if let Some(ref url) = span.link
            && !url.is_empty()
            && !span.text.contains(url.as_str())
        {
            s.push_str(" (");
            s.push_str(url);
            s.push(')');
        }
    }
    s
}

fn ansi_fg(rgb: Rgb) -> String {
    format!("\x1b[38;2;{};{};{}m", rgb.r, rgb.g, rgb.b)
}

fn ansi_bg(rgb: Rgb) -> String {
    format!("\x1b[48;2;{};{};{}m", rgb.r, rgb.g, rgb.b)
}

const fn alert_label(kind: AlertKind) -> &'static str {
    kind.label()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_ansi_osc8_links_and_box_tables() -> Result<(), Box<dyn std::error::Error>> {
        let md = "# Title\n\nSee [Rust](https://www.rust-lang.org/).\n\n| A | B |\n| :--- | ---: |\n| 1 | 2 |\n";
        let idx = DocumentIndex::from_bytes(md.as_bytes().to_vec())?;
        let mut buf = Vec::new();
        render_document(&idx, &mut buf, 80, true, &BreezePalette::breeze_dark())?;
        let out = String::from_utf8(buf)?;
        assert!(out.contains("\x1b]8;;https://www.rust-lang.org/\x1b\\"));
        assert!(out.contains('┌'));
        assert!(out.contains('┘'));
        Ok(())
    }

    #[test]
    fn plain_mode_emits_zero_ansi_escape_bytes() -> Result<(), Box<dyn std::error::Error>> {
        let md = "# Heading\n\n> [!WARNING]\n> Stay safe.\n";
        let idx = DocumentIndex::from_bytes(md.as_bytes().to_vec())?;
        let mut buf = Vec::new();
        render_document(&idx, &mut buf, 80, false, &BreezePalette::breeze_dark())?;
        assert!(!buf.contains(&0x1b));
        let out = String::from_utf8(buf)?;
        assert!(out.contains("[WARNING]"));
        Ok(())
    }

    #[test]
    fn wraps_long_table_cells_without_ellipsis_in_plain_and_ansi()
    -> Result<(), Box<dyn std::error::Error>> {
        let md = "\
| ID | Description | Identifier |
| :-: | :--- | :--- |
| [01](./01-demo.md) | Wraps long prose across multiple lines inside the cell without clipping | `smithay_client_toolkit_layer_shell_overlay` |
| [02](./02-demo.md) | Second row with **bold** and *italic* words | short |
";
        let idx = DocumentIndex::from_bytes(md.as_bytes().to_vec())?;

        let mut plain_buf = Vec::new();
        render_document(
            &idx,
            &mut plain_buf,
            60,
            false,
            &BreezePalette::breeze_dark(),
        )?;
        assert!(!plain_buf.contains(&0x1b));
        let plain = String::from_utf8(plain_buf)?;
        assert!(
            !plain.contains('…'),
            "table must never truncate with ellipsis"
        );
        assert!(plain.contains("Wraps"));
        assert!(plain.contains("clipping"));
        assert!(plain.contains("01"));
        assert!(
            !plain.contains("01-demo.md"),
            "plain table links keep compact label"
        );
        // Every non-empty table line must share the exact same display width <= 60.
        let line_widths: Vec<usize> = plain
            .lines()
            .filter(|l| !l.is_empty())
            .map(str_display_width)
            .collect();
        assert!(line_widths.len() > 6, "expected multi-line wrapped rows");
        let first_w = line_widths.first().copied().unwrap_or(0);
        assert!(first_w <= 60, "table width {first_w} exceeded 60");
        assert!(line_widths.iter().all(|&w| w == first_w));

        // Verify unbroken identifier characters are all preserved across wrapped lines.
        let joined_id_chars: String = plain
            .lines()
            .filter(|l| l.starts_with('│'))
            .filter_map(|l| l.split('│').nth(3))
            .map(str::trim)
            .collect();
        assert!(joined_id_chars.contains("smithay_client_toolkit_layer_shell_overlay"));

        let mut ansi_buf = Vec::new();
        render_document(&idx, &mut ansi_buf, 60, true, &BreezePalette::breeze_dark())?;
        let ansi = String::from_utf8(ansi_buf)?;
        assert!(!ansi.contains('…'));
        assert!(ansi.contains("\x1b]8;;./01-demo.md\x1b\\"));
        assert!(ansi.contains("\x1b]8;;\x1b\\"));
        Ok(())
    }
}
