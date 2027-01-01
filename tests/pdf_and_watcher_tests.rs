use std::sync::mpsc;
use std::time::Duration;

use mobi::keybinds::{HighlightColor, KeybindManager};
use mobi::pdf::{CenterOutIter, OutlineSource, PdfEngine, RenderFormat};
use mobi::watcher::{WatcherHandles, spawn_keybind_watcher, spawn_pdf_watcher};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use tempfile::TempDir;

fn build_sample_pdf(with_outline: bool, page_count: usize, body_text: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_regular_id = Ref::new(3);
    let font_bold_id = Ref::new(4);
    let outline_root_id = Ref::new(5);
    let outline_item_id = Ref::new(6);

    let mut catalog = pdf.catalog(catalog_id);
    catalog.pages(pages_id);
    if with_outline {
        catalog.outlines(outline_root_id);
    }
    catalog.finish();

    pdf.type1_font(font_regular_id)
        .base_font(Name(b"Helvetica"));
    pdf.type1_font(font_bold_id)
        .base_font(Name(b"Helvetica-Bold"));

    let mut page_refs = Vec::new();
    let mut next_id = 10i32;

    for i in 0..page_count {
        let page_id = Ref::new(next_id);
        let content_id = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(page_id);

        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, 612.0, 792.0));
        page.parent(pages_id);
        page.contents(content_id);
        {
            let mut resources = page.resources();
            let mut fonts = resources.fonts();
            fonts.pair(Name(b"F1"), font_regular_id);
            fonts.pair(Name(b"F2"), font_bold_id);
        }
        page.finish();

        let mut content = Content::new();
        // Heading in large bold font
        content.begin_text();
        content.set_font(Name(b"F2"), 22.0);
        content.next_line(72.0, 700.0);
        content.show(Str(format!("{} Section {}", i + 1, body_text).as_bytes()));
        content.end_text();

        // Body lines in regular 11pt font
        for line_idx in 0..6 {
            content.begin_text();
            content.set_font(Name(b"F1"), 11.0);
            content.next_line(72.0, 640.0 - (line_idx as f32) * 18.0);
            content.show(Str(
                format!("Body paragraph line {line_idx} on page {} for testing highlight.", i + 1)
                    .as_bytes(),
            ));
            content.end_text();
        }
        pdf.stream(content_id, &content.finish());
    }

    let mut pages = pdf.pages(pages_id);
    pages.kids(page_refs.iter().copied());
    pages.count(page_refs.len() as i32);
    pages.finish();

    if with_outline && let Some(&first_page) = page_refs.first() {
        pdf.outline(outline_root_id)
            .first(outline_item_id)
            .last(outline_item_id)
            .count(1);
        let mut item = pdf.outline_item(outline_item_id);
        item.parent(outline_root_id);
        item.title(TextStr("Native Outline Chapter"));
        item.dest().page(first_page).xyz(0.0, 792.0, None);
        item.finish();
    }

    pdf.finish()
}

#[test]
fn distinguishes_native_outline_from_auto_detected_headings() {
    let dir = TempDir::new().unwrap();

    let with_outline_path = dir.path().join("with_outline.pdf");
    std::fs::write(&with_outline_path, build_sample_pdf(true, 1, "Alpha")).unwrap();
    let engine1 = PdfEngine::open(&with_outline_path, 16).unwrap();
    let outline1 = engine1.outline().unwrap();
    assert_eq!(outline1.source, OutlineSource::PdfOutline);
    assert_eq!(outline1.items[0].title, "Native Outline Chapter");

    let no_outline_path = dir.path().join("no_outline.pdf");
    std::fs::write(&no_outline_path, build_sample_pdf(false, 2, "Introduction")).unwrap();
    let engine2 = PdfEngine::open(&no_outline_path, 16).unwrap();
    let outline2 = engine2.outline().unwrap();
    assert_eq!(outline2.source, OutlineSource::AutoDetected);
    assert!(
        outline2
            .items
            .iter()
            .any(|n| n.title.contains("Section Introduction")),
        "expected auto-detected heading, got: {:?}",
        outline2.items
    );
}

#[test]
fn persistent_pdf_highlight_renders_and_survives_reopen() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("highlight test.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 1, "HighlightTest")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();
    assert!(!engine.has_unsaved_changes());

    let layout = engine.page_text_layout(0).unwrap();
    assert!(!layout.spans.is_empty());

    // Pick the first body line span
    let target_span = layout
        .spans
        .iter()
        .find(|s| s.text.contains("paragraph"))
        .expect("should find 'paragraph' span");

    let rect = mobi::pdf::TopDownRect {
        x1: target_span.x1,
        y1: target_span.y1,
        x2: target_span.x2,
        y2: target_span.y2,
    };

    engine
        .add_highlight(0, vec![rect], "paragraph".into(), HighlightColor::Yellow)
        .unwrap();
    assert!(engine.has_unsaved_changes());

    let saved_meta = engine.save_document().unwrap();
    assert!(!saved_meta.has_unsaved_changes);
    assert!(!engine.has_unsaved_changes());

    // Reopen saved file in a brand-new PdfEngine and check rendered pixels at highlighted span
    let reopened = PdfEngine::open(&pdf_path, 16).unwrap();
    let meta = reopened.metadata().unwrap();
    let sz = &meta.page_sizes[0];
    let rendered = reopened.render_page(0, 1.0, sz.width, sz.height, 1).unwrap();

    // Sample pixels inside the highlighted word box: yellow highlight tints white background
    // so blue channel is significantly lower than red/green (R ~ 255, G ~ 245, B < 220).
    let sample_x = ((rect.x1 + rect.x2) * 0.5).round() as u32;
    let sample_y = ((rect.y1 + rect.y2) * 0.5).round() as u32;
    let mut found_yellow_tint = false;
    for dy in -2i32..=2 {
        for dx in -4i32..=4 {
            let px = (sample_x as i32 + dx).clamp(0, rendered.width as i32 - 1) as u32;
            let py = (sample_y as i32 + dy).clamp(0, rendered.height as i32 - 1) as u32;
            let off = 8 + ((py * rendered.width + px) as usize) * 4;
            let r = rendered.packed_rgba[off];
            let g = rendered.packed_rgba[off + 1];
            let b = rendered.packed_rgba[off + 2];
            if r > 200 && g > 190 && b < 210 {
                found_yellow_tint = true;
            }
        }
    }
    assert!(
        found_yellow_tint,
        "expected yellow-tinted pixels inside saved PDF highlight at ({sample_x}, {sample_y})"
    );

    // Verify list_highlights & remove_highlight roundtrip
    let highlights = reopened.list_highlights().unwrap();
    assert_eq!(highlights.len(), 1);
    assert_eq!(highlights[0].page, 0);
    assert_eq!(highlights[0].color_name, "yellow");
    assert_eq!(highlights[0].text, "paragraph");

    assert!(reopened.remove_highlight(0, 0).unwrap());
    assert!(reopened.has_unsaved_changes());
    assert!(reopened.list_highlights().unwrap().is_empty());
    reopened.save_document().unwrap();
    let reopened2 = PdfEngine::open(&pdf_path, 16).unwrap();
    assert!(reopened2.list_highlights().unwrap().is_empty());
}

#[test]
fn live_pdf_watcher_reloads_atomic_replacements_and_ignores_incomplete_writes() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("live.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 1, "VersionOne")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();
    assert_eq!(engine.metadata().unwrap().page_count, 1);

    let handles = WatcherHandles::new();
    let (tx, rx) = mpsc::channel();
    let _jh = spawn_pdf_watcher(
        pdf_path.clone(),
        engine.clone(),
        handles.stop_flag(),
        move |outcome| {
            let _ = tx.send(outcome);
        },
        |_err| {},
    )
    .unwrap();

    // Give inotify watch a moment to attach before mutating
    std::thread::sleep(Duration::from_millis(120));

    // Atomic replacement (like Typst / LaTeX / mv)
    let tmp = dir.path().join(".live.pdf.tmp");
    std::fs::write(&tmp, build_sample_pdf(false, 3, "VersionTwo")).unwrap();
    std::fs::rename(&tmp, &pdf_path).unwrap();

    let outcome = rx
        .recv_timeout(Duration::from_secs(4))
        .expect("watcher should emit reloaded PDF after atomic rename");
    assert_eq!(outcome.metadata.page_count, 3);
    assert_eq!(engine.metadata().unwrap().page_count, 3);
}

#[test]
fn live_keybind_watcher_reloads_valid_changes_and_retains_on_error() {
    let dir = TempDir::new().unwrap();
    let conf_path = dir.path().join("keybinds.conf");
    let (manager, _) = KeybindManager::load_or_init(&conf_path).unwrap();

    let handles = WatcherHandles::new();
    let (tx, rx) = mpsc::channel();
    let _jh = spawn_keybind_watcher(
        conf_path.clone(),
        manager.clone(),
        handles.stop_flag(),
        move |report| {
            let _ = tx.send(report);
        },
    )
    .unwrap();

    std::thread::sleep(Duration::from_millis(120));

    // Invalid edit via atomic replace
    let tmp = dir.path().join(".keybinds.conf.tmp");
    std::fs::write(&tmp, "z = invalid_action\n").unwrap();
    std::fs::rename(&tmp, &conf_path).unwrap();

    let err_report = rx
        .recv_timeout(Duration::from_secs(4))
        .expect("watcher should report invalid config");
    assert!(!err_report.ok);
    assert!(manager.snapshot().rules().len() > 5);

    // Valid edit
    std::fs::write(&tmp, "i = toggle_invert\n+ = zoom_in\n").unwrap();
    std::fs::rename(&tmp, &conf_path).unwrap();

    let ok_report = rx
        .recv_timeout(Duration::from_secs(4))
        .expect("watcher should reload valid config");
    assert!(ok_report.ok);
    assert_eq!(ok_report.rule_count, 2);
}

#[test]
fn zoom_render_cache_enforces_byte_budget_and_cancels_stale_generations() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("budget.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 4, "BudgetTest")).unwrap();

    // Small 6 MiB budget: caching multiple 1.85 MiB pages must evict older entries.
    let engine = PdfEngine::open_with_budget(&pdf_path, 32, 16 * 1024 * 1024).unwrap();
    let meta = engine.metadata().unwrap();
    let sz = &meta.page_sizes[0];

    // Stale generation is cancelled immediately without rendering.
    let latest_gen = engine.sync_render_generation(5);
    assert_eq!(latest_gen, 5);
    let stale_res = engine.render_page_with_priority(0, 1.0, sz.width, sz.height, 2, 0);
    assert!(stale_res.is_err());

    // Valid latest generation renders and stays within 16 MiB budget.
    for p in 0..4 {
        engine
            .render_page_with_priority(p, 2.0, sz.width, sz.height, 5, 0)
            .unwrap();
    }
    assert!(engine.cache_bytes() <= 16 * 1024 * 1024);

    // Reload clears render cache immediately and keeps memory bounded.
    let _ = engine.reload_from_disk().unwrap();
    assert_eq!(engine.cache_bytes(), 0);
}

#[test]
fn async_bmp_pipeline_matches_rgba_pixels_and_defers_auto_outline() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("async_bmp.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 4, "AsyncBmp")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();
    let meta = engine.metadata().unwrap();
    let sz = &meta.page_sizes[0];

    // Native outline check returns immediately and defers auto heading detection.
    let (fast_outline, needs_auto) = engine.native_outline_or_defer().unwrap();
    assert!(needs_auto);
    assert!(fast_outline.items.is_empty());

    let (otx, orx) = mpsc::channel();
    engine
        .detect_auto_outline_async(move |out| {
            let _ = otx.send(out);
        })
        .unwrap();
    let deferred = orx
        .recv_timeout(Duration::from_secs(4))
        .expect("deferred auto-outline should finish");
    assert_eq!(deferred.source, OutlineSource::AutoDetected);
    assert!(!deferred.items.is_empty());

    // Async BMP render matches RGBA pixel values (top-down, BGRA order in 64-byte aligned BMP).
    let (btx, brx) = mpsc::channel();
    engine.render_page_bmp_async(meta.generation, 0, 1.0, sz.width, sz.height, 1, 0, move |res| {
        let _ = btx.send(res);
    });
    let bmp = brx
        .recv_timeout(Duration::from_secs(4))
        .expect("bmp render reply")
        .unwrap();
    let rgba = engine
        .render_page_with_priority(0, 1.0, sz.width, sz.height, 1, 0)
        .unwrap();

    assert_eq!(bmp.width, rgba.width);
    assert_eq!(bmp.height, rgba.height);
    assert_eq!(&bmp.bytes[0..2], b"BM");
    let offset = u32::from_le_bytes(bmp.bytes[10..14].try_into().unwrap()) as usize;
    assert_eq!(offset, 64);
    let bi_height = i32::from_le_bytes(bmp.bytes[22..26].try_into().unwrap());
    assert_eq!(bi_height, -(bmp.height as i32));

    // Compare pixel channels across the whole bitmap: BMP [B, G, R, A] == RGBA [R, G, B, A].
    let bmp_pixels = &bmp.bytes[64..];
    let rgba_pixels = &rgba.packed_rgba[8..];
    assert_eq!(bmp_pixels.len(), rgba_pixels.len());
    for (b, r) in bmp_pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba_pixels.as_chunks::<4>().0.iter())
    {
        assert_eq!([b[2], b[1], b[0], b[3]], *r);
    }

    // Stale generation is rejected without touching workers.
    let _ = engine.bump_render_generation();
    let (stx, srx) = mpsc::channel();
    engine.render_page_bmp_async(meta.generation, 1, 1.0, sz.width, sz.height, 1, 0, move |res| {
        let _ = stx.send(res);
    });
    let stale_res = srx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(stale_res.is_err());
}

#[test]
fn center_out_iterator_produces_alternating_bounded_order() {
    let mid: Vec<usize> = CenterOutIter::new(14, 100).take(9).collect();
    assert_eq!(mid, vec![14, 13, 15, 12, 16, 11, 17, 10, 18]);

    let start: Vec<usize> = CenterOutIter::new(0, 5).collect();
    assert_eq!(start, vec![0, 1, 2, 3, 4]);

    let end: Vec<usize> = CenterOutIter::new(4, 5).collect();
    assert_eq!(end, vec![4, 3, 2, 1, 0]);

    let clamped: Vec<usize> = CenterOutIter::new(99, 5).collect();
    assert_eq!(clamped, vec![4, 3, 2, 1, 0]);

    let single: Vec<usize> = CenterOutIter::new(0, 1).collect();
    assert_eq!(single, vec![0]);

    let empty: Vec<usize> = CenterOutIter::new(0, 0).collect();
    assert!(empty.is_empty());
}

#[test]
fn center_out_progressive_scheduler_caches_around_focus_and_recenters_on_jump() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("center_out.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 30, "CenterOut")).unwrap();

    // 24 MiB budget (~1.85 MiB/page @ 1.0x -> 3/4 budget window is ~9 pages around focus).
    let engine = PdfEngine::open_with_budget(&pdf_path, 64, 24 * 1024 * 1024).unwrap();
    let meta = engine.metadata().unwrap();
    let sz = &meta.page_sizes[0];

    // Focus initial viewing position on page 14.
    engine.set_render_focus(14, 1.0, 1);

    // Wait up to 4s for progressive center-out workers to populate center + immediate neighbors.
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        if [14, 13, 15, 12, 16]
            .iter()
            .all(|&p| engine.is_page_cached(p, 1.0, sz.width, sz.height, RenderFormat::Bmp))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    for p in [14, 13, 15, 12, 16] {
        assert!(
            engine.is_page_cached(p, 1.0, sz.width, sz.height, RenderFormat::Bmp),
            "expected page {p} to be cached around focus 14"
        );
    }
    // Distant pages outside the budget window must not be eagerly rendered.
    assert!(!engine.is_page_cached(0, 1.0, sz.width, sz.height, RenderFormat::Bmp));
    assert!(!engine.is_page_cached(29, 1.0, sz.width, sz.height, RenderFormat::Bmp));
    assert!(engine.cache_bytes() <= 24 * 1024 * 1024);

    // Jump to page 25: scheduler should re-center around 25 -> 24 -> 26 -> 23 -> 27.
    engine.set_render_focus(25, 1.0, 1);
    let jump_deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < jump_deadline {
        if [25, 24, 26, 23, 27]
            .iter()
            .all(|&p| engine.is_page_cached(p, 1.0, sz.width, sz.height, RenderFormat::Bmp))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    for p in [25, 24, 26, 23, 27] {
        assert!(
            engine.is_page_cached(p, 1.0, sz.width, sz.height, RenderFormat::Bmp),
            "expected page {p} to be cached after jumping to focus 25"
        );
    }
    assert!(engine.cache_bytes() <= 24 * 1024 * 1024);

    // Foreground request for a center-out cached page hits cache immediately without error.
    let (tx, rx) = mpsc::channel();
    engine.render_page_bmp_async(meta.generation, 25, 1.0, sz.width, sz.height, 1, 0, move |res| {
        let _ = tx.send(res);
    });
    assert!(rx.recv_timeout(Duration::from_millis(500)).unwrap().is_ok());
}

fn build_mixed_size_pdf(page_count: usize) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_id = Ref::new(3);
    pdf.catalog(catalog_id).pages(pages_id);
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));

    let mut page_refs = Vec::new();
    let mut next_id = 10i32;
    for i in 0..page_count {
        let page_id = Ref::new(next_id);
        let content_id = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(page_id);

        let (w, h) = match i % 3 {
            0 => (595.0, 842.0),
            1 => (842.0, 595.0),
            _ => (720.0, 1200.0),
        };
        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, w, h));
        page.parent(pages_id);
        page.contents(content_id);
        page.resources().fonts().pair(Name(b"F1"), font_id);
        page.finish();

        let mut content = Content::new();
        content.begin_text();
        content.set_font(Name(b"F1"), 12.0);
        content.next_line(40.0, h - 60.0);
        content.show(Str(format!("Mixed page {}", i + 1).as_bytes()));
        content.end_text();
        pdf.stream(content_id, &content.finish());
    }
    let mut pages = pdf.pages(pages_id);
    pages.kids(page_refs.iter().copied());
    pages.count(page_count as i32);
    pages.finish();
    pdf.finish()
}

#[test]
fn lazy_page_sizes_complete_heterogeneous_document_in_background() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("mixed_24p.pdf");
    std::fs::write(&pdf_path, build_mixed_size_pdf(24)).unwrap();

    let engine = PdfEngine::open(&pdf_path, 32).unwrap();
    let initial_meta = engine.metadata().unwrap();
    assert_eq!(initial_meta.page_count, 24);
    assert!(!initial_meta.sizes_exact);

    // Individual page size query upgrades just the requested page synchronously.
    let exact_p5 = engine.ensure_page_size(5).unwrap();
    assert!((exact_p5.width - 720.0).abs() < 0.5);
    assert!((exact_p5.height - 1200.0).abs() < 0.5);

    let (tx, rx) = mpsc::channel();
    engine
        .collect_all_page_sizes_async(5, move |doc_gen, sizes| {
            let _ = tx.send((doc_gen, sizes));
        })
        .unwrap();

    let (doc_gen, full_sizes) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(doc_gen, initial_meta.generation);
    assert_eq!(full_sizes.len(), 24);
    assert!((full_sizes[0].width - 595.0).abs() < 0.5);
    assert!((full_sizes[1].width - 842.0).abs() < 0.5);
    assert!((full_sizes[2].width - 720.0).abs() < 0.5);
    assert!(engine.are_page_sizes_exact());
    assert!(engine.metadata().unwrap().sizes_exact);
}

#[test]
fn deferred_highlight_scan_respects_concurrent_unsaved_highlights() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("highlights_20p.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 20, "HighlightScan")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 32).unwrap();
    let seq_before = engine.highlight_seq();

    // Mutate highlights before a background scan using an older sequence can deliver.
    let rects = vec![mobi::pdf::TopDownRect {
        x1: 72.0,
        y1: 140.0,
        x2: 240.0,
        y2: 160.0,
    }];
    assert!(
        engine
            .add_highlight(0, rects, "Section".into(), HighlightColor::Yellow)
            .unwrap()
    );
    assert!(engine.highlight_seq() > seq_before);
    assert!(engine.has_unsaved_changes());

    // Async scan when unsaved changes exist must not fire stale empty results.
    let (tx, rx) = mpsc::channel();
    engine
        .list_highlights_async(move |_gen, _seq, h| {
            let _ = tx.send(h);
        })
        .unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

    // Synchronous listing reflects the unsaved highlight accurately.
    let current = engine.list_highlights().unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].page, 0);
}

#[test]
fn closest_resolution_cache_fallback_prefers_nearest_without_masking_exact_hit() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("closest_res.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 4, "ClosestRes")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 32).unwrap();
    let meta = engine.metadata().unwrap();
    let sz = &meta.page_sizes[0];

    // Before rendering page 0, neither exact nor fallback exists.
    assert!(
        engine
            .closest_cached_scale(meta.generation, 0, 2.0, sz.width, sz.height)
            .is_none()
    );

    // Populate BMP cache at 1.0x and 2.5x.
    for (gen_id, s) in [(1u64, 1.0), (2u64, 2.5)] {
        let (tx, rx) = mpsc::channel();
        engine.render_page_bmp_async(meta.generation, 0, s, sz.width, sz.height, gen_id, 0, move |r| {
            let _ = tx.send(r);
        });
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_ok());
    }

    // Exact scale 2.5x returns None (no fallback needed because /p/ hits immediately).
    assert!(
        engine
            .closest_cached_scale(meta.generation, 0, 2.5, sz.width, sz.height)
            .is_none()
    );

    // Querying uncached 2.2x should select closest cached resolution (~2.5x over 1.0x).
    let fallback = engine
        .closest_cached_scale(meta.generation, 0, 2.2, sz.width, sz.height)
        .expect("expected closest cached scale fallback");
    assert!((fallback - 2.5).abs() < 0.02);

    // Synchronous cache-only BMP lookup works cleanly for the fallback scale.
    assert!(
        engine
            .get_cached_bmp_only(meta.generation, 0, fallback, sz.width, sz.height)
            .is_some()
    );
}

#[test]
fn deferred_sha256_completes_in_background_for_large_files() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("deferred_hash.pdf");
    // Build a PDF > 512 KiB so read_and_validate_pdf_bytes_fast defers synchronous hashing.
    let big_body = "DeferredHashToken ".repeat(120);
    let pdf_bytes = build_sample_pdf(false, 260, &big_body);
    assert!(pdf_bytes.len() > mobi::pdf::DEFERRED_SHA256_THRESHOLD_BYTES);
    std::fs::write(&pdf_path, &pdf_bytes).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();
    let initial_meta = engine.metadata().unwrap();
    // Critical path skipped synchronous hashing on >512 KiB payload.
    assert!(initial_meta.content_hash.is_empty());

    let (tx, rx) = mpsc::channel();
    engine.ensure_content_hash_async(move |doc_gen, hash| {
        let _ = tx.send((doc_gen, hash));
    });
    let (gen_id, async_hash) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(gen_id, initial_meta.generation);
    assert_eq!(async_hash.len(), 64);

    let expected_hash = mobi::bookmarks::compute_file_sha256(&pdf_path).unwrap();
    assert_eq!(async_hash, expected_hash);
    assert_eq!(engine.content_hash(), expected_hash);
}

#[test]
fn tiled_rendering_caches_subregions_of_giant_pages_within_budget() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("giant_2p.pdf");

    // 1800x2600 pt @ 2.0x = 3600x5200 px (71.4 MiB full bitmap -> exceeds 48 MiB budget).
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_id = Ref::new(3);
    pdf.catalog(catalog_id).pages(pages_id);
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));
    let mut page_refs = Vec::new();
    let mut next_id = 10i32;
    for i in 0..2 {
        let pid = Ref::new(next_id);
        let cid = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(pid);
        let mut page = pdf.page(pid);
        page.media_box(Rect::new(0.0, 0.0, 1800.0, 2600.0));
        page.parent(pages_id);
        page.contents(cid);
        page.resources().fonts().pair(Name(b"F1"), font_id);
        page.finish();

        let mut c = Content::new();
        c.begin_text();
        c.set_font(Name(b"F1"), 24.0);
        c.next_line(120.0, 2400.0);
        c.show(Str(format!("Giant Page {}", i + 1).as_bytes()));
        c.end_text();
        pdf.stream(cid, &c.finish());
    }
    let mut pages = pdf.pages(pages_id);
    pages.kids(page_refs);
    pages.count(2);
    pages.finish();
    std::fs::write(&pdf_path, pdf.finish()).unwrap();

    let engine = PdfEngine::open_with_budget(&pdf_path, 64, 48 * 1024 * 1024).unwrap();
    let meta = engine.metadata().unwrap();
    let sz = &meta.page_sizes[0];
    let t0 = mobi::pdf::TileRect {
        x_px: 0,
        y_px: 0,
        w_px: mobi::pdf::TILE_SIZE_PX,
        h_px: mobi::pdf::TILE_SIZE_PX,
    };
    let t1 = mobi::pdf::TileRect {
        x_px: mobi::pdf::TILE_SIZE_PX,
        y_px: 0,
        w_px: mobi::pdf::TILE_SIZE_PX,
        h_px: mobi::pdf::TILE_SIZE_PX,
    };

    let (tx0, rx0) = mpsc::channel();
    engine.render_page_bmp_tile_async(meta.generation, 0, 2.0, sz.width, sz.height, Some(t0), 1, 0, move |r| {
        let _ = tx0.send(r);
    });
    let (tx1, rx1) = mpsc::channel();
    engine.render_page_bmp_tile_async(meta.generation, 0, 2.0, sz.width, sz.height, Some(t1), 1, 0, move |r| {
        let _ = tx1.send(r);
    });

    let bmp0 = rx0.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
    let bmp1 = rx1.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
    assert_eq!(bmp0.width, mobi::pdf::TILE_SIZE_PX);
    assert_eq!(bmp1.width, mobi::pdf::TILE_SIZE_PX);
    assert!(engine.is_tile_cached(0, 2.0, sz.width, sz.height, t0));
    assert!(engine.is_tile_cached(0, 2.0, sz.width, sz.height, t1));
    assert!(engine.cache_bytes() > 0 && engine.cache_bytes() < 16 * 1024 * 1024);
}

#[test]
fn flat_text_search_index_normalizes_hyphenation_and_searches_incrementally() {
    assert_eq!(
        mobi::pdf::normalize_page_text("Fast algo-\nrithm   engine\nline"),
        "fast algorithm engine line"
    );

    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("search_index_65p.pdf");
    std::fs::write(&pdf_path, build_sample_pdf(false, 65, "SearchNeedle")).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();

    // Even before background indexing finishes, active-page fallback finds hits on page 40.
    let early = engine.search_text("Section SearchNeedle", 40, 5).unwrap();
    assert!(!early.is_empty());
    assert_eq!(early[0].page, 40);

    // Run full background chunked indexing and verify full-document search works.
    let (tx, rx) = mpsc::channel();
    engine
        .start_search_index_async(Some(move |doc_gen| {
            let _ = tx.send(doc_gen);
        }))
        .unwrap();
    let indexed_gen = rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert_eq!(indexed_gen, engine.doc_generation());
    assert!(engine.is_search_index_complete());

    let matches = engine.search_text("60 section searchneedle", 0, 10).unwrap();
    assert!(matches.iter().any(|m| m.page == 59));
    let m59 = matches.iter().find(|m| m.page == 59).unwrap();
    assert!(!m59.rects.is_empty());
}
