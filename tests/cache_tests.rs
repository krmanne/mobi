use std::time::Duration;

use mobi::cache::DiskCache;
use mobi::config::AppSettings;
use mobi::pdf::{OutlineSource, PdfEngine};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use tempfile::TempDir;

fn build_mixed_test_pdf(page_count: usize, marker: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_reg = Ref::new(3);
    let font_bold = Ref::new(4);
    pdf.catalog(catalog_id).pages(pages_id);
    pdf.type1_font(font_reg).base_font(Name(b"Helvetica"));
    pdf.type1_font(font_bold)
        .base_font(Name(b"Helvetica-Bold"));

    let mut page_refs = Vec::with_capacity(page_count);
    let mut next_id = 10i32;
    for i in 0..page_count {
        let pid = Ref::new(next_id);
        let cid = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(pid);
        let (w, h) = match i % 2 {
            0 => (595.0, 842.0),
            _ => (720.0, 1000.0),
        };
        let mut page = pdf.page(pid);
        page.media_box(Rect::new(0.0, 0.0, w, h));
        page.parent(pages_id);
        page.contents(cid);
        {
            let mut res = page.resources();
            let mut fonts = res.fonts();
            fonts.pair(Name(b"F1"), font_reg);
            fonts.pair(Name(b"F2"), font_bold);
        }
        page.finish();

        let mut c = Content::new();
        c.begin_text();
        c.set_font(Name(b"F2"), 22.0);
        c.next_line(60.0, h - 80.0);
        c.show(Str(format!("{marker} Heading {}", i + 1).as_bytes()));
        c.end_text();
        c.begin_text();
        c.set_font(Name(b"F1"), 11.0);
        c.next_line(60.0, h - 130.0);
        c.show(Str(format!("Body token {marker} page {}", i + 1).as_bytes()));
        c.end_text();
        pdf.stream(cid, &c.finish());
    }
    let mut pages = pdf.pages(pages_id);
    pages.kids(page_refs);
    pages.count(page_count as i32);
    pages.finish();
    pdf.finish()
}

#[test]
fn l2_disk_cache_persists_across_restarts_and_invalidates_on_modify() {
    let dir = TempDir::new().unwrap();
    let cache_dir = dir.path().join("cache");
    let pdf_path = dir.path().join("cached_doc.pdf");
    std::fs::write(&pdf_path, build_mixed_test_pdf(20, "VersionOne")).unwrap();

    // First session populates L2 outline, exact page sizes, and page text.
    {
        let dc = DiskCache::open(cache_dir.clone(), true, 5, 64 * 1024 * 1024);
        let engine = PdfEngine::open_with_options(&pdf_path, 16, 24 * 1024 * 1024, Some(dc.clone())).unwrap();
        assert!(!engine.are_page_sizes_exact());

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        engine.collect_all_page_sizes_async(0, move |_, _| {
            let _ = done_tx.send(());
        }).unwrap();
        done_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        let (out_tx, out_rx) = std::sync::mpsc::channel();
        engine.detect_auto_outline_async(move |o| {
            let _ = out_tx.send(o);
        }).unwrap();
        let outline = out_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(outline.source, OutlineSource::AutoDetected);

        let text = engine.page_text_layout(3).unwrap();
        assert!(text.spans.iter().any(|s| s.text.contains("VersionOne")));
        dc.flush();
        assert_eq!(dc.stats().cached_documents, 1);
    }

    // Second session hits L2 cache immediately without deferring sizes or outline!
    {
        let dc = DiskCache::open(cache_dir.clone(), true, 5, 64 * 1024 * 1024);
        let engine = PdfEngine::open_with_options(&pdf_path, 16, 24 * 1024 * 1024, Some(dc.clone())).unwrap();
        assert!(engine.are_page_sizes_exact());
        let (outline, needs_defer) = engine.native_outline_or_defer().unwrap();
        assert!(!needs_defer);
        assert_eq!(outline.source, OutlineSource::AutoDetected);
        let text = engine.page_text_layout(3).unwrap();
        assert!(text.spans.iter().any(|s| s.text.contains("VersionOne")));
        assert!(dc.stats().hits >= 2);
    }

    // Modify the PDF externally: L2 cache must invalidate stale VersionOne data automatically.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&pdf_path, build_mixed_test_pdf(22, "VersionTwo")).unwrap();
    {
        let dc = DiskCache::open(cache_dir, true, 5, 64 * 1024 * 1024);
        let engine = PdfEngine::open_with_options(&pdf_path, 16, 24 * 1024 * 1024, Some(dc.clone())).unwrap();
        assert!(!engine.are_page_sizes_exact());
        let text = engine.page_text_layout(3).unwrap();
        assert!(text.spans.iter().any(|s| s.text.contains("VersionTwo")));
        assert!(dc.stats().invalidations >= 1);
    }
}

#[test]
fn l2_disk_cache_evicts_beyond_max_5_docs_and_recovers_corrupt_entries() {
    let dir = TempDir::new().unwrap();
    let cache_dir = dir.path().join("cache_lru");
    let dc = DiskCache::open(cache_dir.clone(), true, 5, 64 * 1024 * 1024);

    let mut paths = Vec::new();
    for i in 0..7 {
        let p = dir.path().join(format!("doc_{i}.pdf"));
        std::fs::write(&p, build_mixed_test_pdf(4, &format!("Doc{i}"))).unwrap();
        let engine = PdfEngine::open_with_options(&p, 16, 24 * 1024 * 1024, Some(dc.clone())).unwrap();
        let _ = engine.page_text_layout(0).unwrap();
        dc.flush();
        paths.push(p);
    }
    let st = dc.stats();
    assert_eq!(st.cached_documents, 5);
    assert!(st.evictions >= 2);

    // Corrupt a cached text file and ensure fallback re-extracts without crashing.
    let engine = PdfEngine::open_with_options(&paths[6], 16, 24 * 1024 * 1024, Some(dc.clone())).unwrap();
    for entry in walk_json_files(&cache_dir.join("docs")) {
        if entry.file_name().and_then(|s| s.to_str()) == Some("0.text.json") {
            std::fs::write(entry, b"{corrupt json").unwrap();
        }
    }
    let recovered = engine.page_text_layout(0).unwrap();
    assert!(recovered.spans.iter().any(|s| s.text.contains("Doc6")));

    // Settings loader + disabled cache path work cleanly.
    let settings_path = dir.path().join("settings.conf");
    std::fs::write(
        &settings_path,
        "persistent_cache_enabled = false\npersistent_cache_max_documents = 3\n",
    )
    .unwrap();
    let parsed = AppSettings::load_or_default(&settings_path);
    assert!(!parsed.persistent_cache_enabled);
    assert_eq!(parsed.persistent_cache_max_documents, 3);
}

fn walk_json_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk_json_files(&p));
            } else if p.extension().and_then(|s| s.to_str()) == Some("json") {
                out.push(p);
            }
        }
    }
    out
}
