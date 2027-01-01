//! Integration tests verifying `marktiny-core` against the shared fixtures.

use std::path::{Path, PathBuf};

use marktiny_core::{
    AlertKind, BreezePalette, ChunkKind, DocumentIndex, ParsedBlock, ViewerConfig,
    active_toc_index, find_unicode_match_ranges, parse_block, plain_text_for_copy, search_document,
};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

#[test]
fn comprehensive_gfm_fixture_indexes_and_parses_all_features()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = fixtures_dir().join("comprehensive_gfm.md");
    let index = DocumentIndex::from_path(&fixture)?;
    assert!(!index.is_empty());
    assert!(index.toc().len() >= 8);

    let mut saw_note = false;
    let mut saw_tip = false;
    let mut saw_warning = false;
    let mut saw_rust_fence_with_blank_lines = false;
    let mut saw_table = false;
    let mut saw_task_list = false;

    for idx in 0..index.block_count() {
        let slice = index.slice_str(idx).ok_or("missing block slice")?;
        let parsed = parse_block(slice);
        let copied = plain_text_for_copy(&parsed);
        assert!(
            !copied.is_empty() || matches!(parsed, ParsedBlock::Heading { .. }),
            "unexpected empty copy text for block {idx}"
        );
        match parsed {
            ParsedBlock::BlockQuote {
                alert: Some(AlertKind::Note),
                ..
            } => saw_note = true,
            ParsedBlock::BlockQuote {
                alert: Some(AlertKind::Tip),
                ..
            } => saw_tip = true,
            ParsedBlock::BlockQuote {
                alert: Some(AlertKind::Warning),
                ..
            } => saw_warning = true,
            ParsedBlock::CodeBlock {
                language: Some(ref lang),
                ref code,
            } if lang == "rust" && code.contains("\n\n") => {
                saw_rust_fence_with_blank_lines = true;
            }
            ParsedBlock::Table {
                ref headers,
                ref rows,
                ..
            } if headers.len() == 4 && rows.len() == 4 => saw_table = true,
            ParsedBlock::List { ref items, .. }
                if items.iter().any(|item| item.checked == Some(true))
                    && items.iter().any(|item| item.checked == Some(false)) =>
            {
                saw_task_list = true;
            }
            _ => {}
        }
    }

    assert!(saw_note, "expected [!NOTE] alert");
    assert!(saw_tip, "expected [!TIP] alert");
    assert!(saw_warning, "expected [!WARNING] alert");
    assert!(
        saw_rust_fence_with_blank_lines,
        "expected Rust code fence preserving internal blank lines"
    );
    assert!(saw_table, "expected 4x4 GFM table");
    assert!(saw_task_list, "expected task list with checked/unchecked");

    // Verify Unicode search highlighting on accented Spanish text.
    let es_hits = search_document(&index, "diseño");
    assert!(!es_hits.is_empty(), "expected Spanish 'diseño' hit");
    for hit in es_hits {
        let slice = index.slice_str(hit.block_index).ok_or("missing slice")?;
        let ranges = find_unicode_match_ranges(slice, "diseño");
        assert!(!ranges.is_empty());
        for range in ranges {
            assert!(slice.get(range).is_some());
        }
    }

    // Verify active TOC lookup at first and last heading.
    let first_toc = index.toc().first().ok_or("missing first toc")?;
    let last_toc = index.toc().last().ok_or("missing last toc")?;
    assert_eq!(
        active_toc_index(index.toc(), first_toc.block_index),
        Some(0)
    );
    assert_eq!(
        active_toc_index(index.toc(), last_toc.block_index),
        Some(index.toc().len() - 1)
    );

    Ok(())
}

#[test]
fn edge_cases_fixture_splits_consecutive_fences_and_handles_raw_html()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = fixtures_dir().join("edge_cases.md");
    let index = DocumentIndex::from_path(&fixture)?;

    let fence_count = index
        .blocks()
        .iter()
        .filter(|b| b.kind == ChunkKind::CodeFence)
        .count();
    assert_eq!(fence_count, 2, "expected tilde + backtick fences separated");

    for idx in 0..index.block_count() {
        let slice = index.slice_str(idx).ok_or("missing slice")?;
        let parsed = parse_block(slice);
        let _ = plain_text_for_copy(&parsed);
    }

    Ok(())
}

#[test]
fn every_fixture_parses_and_searches_without_panics() -> Result<(), Box<dyn std::error::Error>> {
    let dir = fixtures_dir();
    let mut md_files = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("md") {
            md_files.push(path);
        }
    }
    assert!(!md_files.is_empty(), "no fixtures in {}", dir.display());

    for path in &md_files {
        let index = DocumentIndex::from_path(path)?;
        assert!(
            !index.is_empty(),
            "fixture '{}' should not be empty",
            path.display()
        );
        for idx in 0..index.block_count() {
            let slice = index.slice_str(idx).ok_or("missing slice")?;
            let parsed = parse_block(slice);
            let _ = plain_text_for_copy(&parsed);
            // Exercise Unicode highlight matching with Spanish accented terms and em-dash.
            for query in ["evaluación", "diseño", "—", "Wayland"] {
                for range in find_unicode_match_ranges(slice, query) {
                    assert!(
                        slice.get(range).is_some(),
                        "invalid UTF-8 range in '{}'",
                        path.display()
                    );
                }
            }
        }
    }

    // Sanity check Breeze palette & config defaults never panic.
    let _dark = BreezePalette::from_kdeglobals_or_default(Some(true));
    let _light = BreezePalette::from_kdeglobals_or_default(Some(false));
    let _cfg = ViewerConfig::load_or_default();

    Ok(())
}
