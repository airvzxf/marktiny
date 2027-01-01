# Markdown Viewer Comprehensive GFM Fixture

Welcome to the **Markdown Viewer** shared benchmark and UX fixture. This document exercises
soft line-wrapping across multiple source lines that should collapse into a single readable
paragraph, alongside *italic text*, **bold text**, ~~strikethrough~~, `inline_code()`, and
[clickable links](https://www.rust-lang.org/).

Here is a line with an explicit hard line break  
followed immediately by a second line inside the same paragraph.

---

## Architecture & Domain Rules

### Typography and Unicode Support

Testing accented Spanish prose, typographic punctuation, and symbols:
Diseño arquitectónico en Linux KDE Plasma 6 (Wayland) — rápido, liviano y seguro.
Arrow & math symbols: → ← ≥ ≤ ≠ ≈ ∞ · 🦀

> [!NOTE]
> GitHub-style note callouts should stand out clearly with a dedicated accent color and
> readable badge in both CLI ANSI output and desktop GUI windows.

> [!TIP]
> Press `/` to search across blocks, `t` to toggle the Table of Contents sidebar, and `r`
> to reload from disk without losing your current reading position.

> [!WARNING]
> Opening untrusted Markdown files must never execute embedded scripts or dereference
> unsafe pointers when external editors truncate files.

### Nested Lists and Task Lists

- [x] Parse CommonMark + GFM tables cleanly
- [x] Preserve blank lines inside fenced code blocks
- [ ] Add incremental Wayland QuickLook mode (Phase 2)
  - Nested bullet item with **bold** and `code_span`
  - Second nested bullet item
    1. Deeply nested ordered item one
    2. Deeply nested ordered item two

1. First ordered step
2. Second ordered step with [KDE Plasma](https://kde.org/plasma-desktop/) link
3. Third ordered step

---

## Fenced Code Blocks With Internal Blank Lines

A critical business rule: block chunkers must **never** split a fenced code block when it
contains empty lines (`\n\n`).

```rust
use std::path::Path;

/// Parses a Markdown document without panicking.
pub fn load_document(path: &Path) -> Result<String, std::io::Error> {
    let raw = std::fs::read_to_string(path)?;

    // Notice the blank lines above and below inside this Rust fence!
    if raw.is_empty() {
        return Ok(String::from("# Empty Document\n"));
    }

    Ok(raw)
}
```

```bash
#!/usr/bin/env bash
set -euo pipefail

# Blank line below inside bash fence
echo "Testing KDE Plasma 6 Wayland rendering"
```

```mermaid
flowchart LR
    A["Markdown Source"] --> B["Core Parser"]

    B --> C["CLI ANSI"]
    B --> D["GUI Window"]
```

---

## GFM Tables With Column Alignment

| Component | Target Latency | Memory Profile | Alignment Test |
| :--- | :---: | :---: | ---: |
| `core` | < 1 ms | Zero-copy slices | 100% |
| `cli` | ~2 ms | Streaming ANSI | 99.5% |
| `gui` (`A`) | ~12 ms | CPU `wl_shm` (0 VRAM) | 12.4 MB |
| `gui` (`B`) | ~30 ms | Virtualized $O(1)$ | 38.0 MB |

---

## Blockquotes and Deep Headings

> "Simplicity is prerequisite for reliability."
>
> — Edsger W. Dijkstra, nested inside a multi-paragraph blockquote.

#### Level 4 Heading: Search Target Alpha

This paragraph contains repeated searchable keywords: **Wayland**, **KDE**, **Breeze**, and
**Wayland** again so search navigation (`n` / `N`) can step across multiple matches cleanly.

##### Level 5 Heading: Performance Notes

Final verification paragraph confirming clean bottom padding and scroll bounds.

###### Level 6 Heading: End of Fixture
