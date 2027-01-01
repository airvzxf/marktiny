use std::path::PathBuf;

use marktiny_core::{BreezePalette, DocumentIndex, ViewerConfig};
use marktiny_render::{CpuLayoutEngine, HitAction, ViewerState};
use tiny_skia::Pixmap;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[test]
fn renders_comprehensive_gfm_headlessly_with_hits_and_non_blank_pixels()
-> Result<(), Box<dyn std::error::Error>> {
    let index = DocumentIndex::from_path(&fixture_path("comprehensive_gfm.md"))?;
    let mut state = ViewerState::new(
        "comprehensive_gfm.md",
        BreezePalette::breeze_dark(),
        ViewerConfig::default(),
        !index.toc().is_empty(),
    );
    let mut engine = CpuLayoutEngine::new();
    let mut pixmap = Pixmap::new(1280, 800).ok_or("failed to allocate pixmap")?;

    let layout = engine.render_frame(&mut pixmap, &index, &mut state, 1.0)?;
    assert!(!layout.visible_blocks.is_empty());
    assert!(layout.toc_rect.is_some());
    assert!(layout.scrollbar_track.is_some());
    assert!(
        layout
            .hits
            .iter()
            .any(|h| matches!(h.action, HitAction::JumpToBlock(_))),
        "expected TOC jump hit regions"
    );

    let bg = state.palette.bg_canvas;
    let non_bg_pixels = pixmap
        .pixels()
        .iter()
        .filter(|p| p.red() != bg.r || p.green() != bg.g || p.blue() != bg.b)
        .count();
    assert!(
        non_bg_pixels > 5_000,
        "expected rich non-background rasterized pixels, got {non_bg_pixels}"
    );

    // Jump to code fence block and confirm CopyCodeBlock hit region is emitted.
    let code_block_idx = index
        .blocks()
        .iter()
        .position(|b| matches!(b.kind, marktiny_core::ChunkKind::CodeFence))
        .ok_or("expected at least one code fence in fixture")?;
    state.jump_to_block(code_block_idx, index.block_count());
    let layout2 = engine.render_frame(&mut pixmap, &index, &mut state, 1.0)?;
    assert!(
        layout2
            .hits
            .iter()
            .any(|h| matches!(h.action, HitAction::CopyCodeBlock(i) if i == code_block_idx)),
        "expected Copy badge hit region on visible code block"
    );

    // Zooming preserves ScrollAnchor block_index.
    state.zoom_in();
    assert_eq!(state.anchor.block_index, code_block_idx);

    // Verify rock-steady total_doc_height & reaching bottom of document via wheel scroll.
    state.zoom_reset();
    state.jump_to_block(0, index.block_count());
    let top_layout = engine.render_frame(&mut pixmap, &index, &mut state, 1.0)?;
    assert!(
        !top_layout.toc_overflows,
        "short TOC should not steal wheel events"
    );
    assert!(
        top_layout.max_scroll_y > 100.0,
        "fixture must be scrollable"
    );

    engine.scroll_by_pixels(&index, &mut state, 100_000.0, 1280, 800, 1.0);
    // Settle smooth scroll immediately for test assertion.
    state.set_scroll_immediate(state.target_scroll_y, top_layout.max_scroll_y);
    let bottom_layout = engine.render_frame(&mut pixmap, &index, &mut state, 1.0)?;
    assert!(
        (bottom_layout.total_doc_height - top_layout.total_doc_height).abs() < 1.0,
        "scrollbar total_doc_height must remain constant while scrolling"
    );
    assert_eq!(
        bottom_layout.visible_blocks.end,
        index.block_count(),
        "scrolling to bottom must reach the very last block"
    );

    Ok(())
}

#[test]
fn renders_unicode_search_highlights_and_exports_png() -> Result<(), Box<dyn std::error::Error>> {
    let index = DocumentIndex::from_path(&fixture_path("comprehensive_gfm.md"))?;
    let mut state = ViewerState::new(
        "comprehensive_gfm.md",
        BreezePalette::breeze_light(),
        ViewerConfig::default(),
        true,
    );
    state.search_open = true;
    state.search_query = String::from("diseño");
    state.search_hits = marktiny_core::search_document(&index, &state.search_query);
    state.active_hit = Some(0);

    let mut engine = CpuLayoutEngine::new();
    let out_png = std::env::temp_dir().join("marktiny_headless_test.png");
    let layout = engine.render_to_png(&index, &mut state, 1024, 640, 1.0, &out_png)?;
    assert!(!layout.visible_blocks.is_empty());

    let meta = std::fs::metadata(&out_png)?;
    assert!(meta.len() > 2_000, "expected valid non-empty PNG file");
    let _ = std::fs::remove_file(&out_png);
    Ok(())
}

#[test]
fn renders_wide_multiline_tables_with_wrapped_cells() -> Result<(), Box<dyn std::error::Error>> {
    let index = DocumentIndex::from_path(&fixture_path("wide_table.md"))?;
    let table_block_idx = index
        .blocks()
        .iter()
        .position(|b| matches!(b.kind, marktiny_core::ChunkKind::Table))
        .ok_or("expected a table in wide_table.md")?;

    let mut state = ViewerState::new(
        "wide_table.md",
        BreezePalette::breeze_dark(),
        ViewerConfig::default(),
        true,
    );
    state.jump_to_block(table_block_idx, index.block_count());

    let mut engine = CpuLayoutEngine::new();
    let out_png = std::env::temp_dir().join("marktiny_wide_table_test.png");
    let wide_layout = engine.render_to_png(&index, &mut state, 1280, 900, 1.0, &out_png)?;
    // With one line per row the whole document would take less than 400 px.
    assert!(
        wide_layout.total_doc_height > 600.0,
        "expected wrapped multi-line table height > 600, got {}",
        wide_layout.total_doc_height
    );
    assert!(
        wide_layout.visible_blocks.contains(&table_block_idx),
        "expected table block {table_block_idx} to be visible"
    );
    let meta = std::fs::metadata(&out_png)?;
    assert!(meta.len() > 5_000, "expected rich rendered table PNG");
    let _ = std::fs::remove_file(&out_png);

    let mut narrow_pixmap = Pixmap::new(960, 720).ok_or("failed to allocate narrow pixmap")?;
    let narrow_layout = engine.render_frame(&mut narrow_pixmap, &index, &mut state, 1.0)?;
    assert!(
        narrow_layout.total_doc_height >= wide_layout.total_doc_height,
        "narrower viewport should wrap table cells onto equal or greater height"
    );
    Ok(())
}
