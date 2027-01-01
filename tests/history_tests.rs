use mobi::cli::resolve_last_opened_from_history;
use mobi::history::{HistoryStore, ReadingPosition};
use mobi::pdf::PdfEngine;
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use tempfile::TempDir;

fn build_pdf(pages: usize, label: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_id = Ref::new(3);
    pdf.catalog(catalog_id).pages(pages_id).finish();
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));

    let mut page_refs = Vec::new();
    let mut next_id = 10i32;
    for i in 0..pages {
        let pid = Ref::new(next_id);
        let cid = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(pid);

        let mut p = pdf.page(pid);
        p.media_box(Rect::new(0.0, 0.0, 612.0, 792.0));
        p.parent(pages_id);
        p.contents(cid);
        p.resources().fonts().pair(Name(b"F1"), font_id);
        p.finish();

        let mut c = Content::new();
        c.begin_text();
        c.set_font(Name(b"F1"), 14.0);
        c.next_line(72.0, 700.0);
        c.show(Str(format!("{label} page {}", i + 1).as_bytes()));
        c.end_text();
        pdf.stream(cid, &c.finish());
    }

    let mut ps = pdf.pages(pages_id);
    ps.kids(page_refs);
    ps.count(pages as i32);
    ps.finish();
    pdf.finish()
}

#[test]
fn history_keeps_most_recent_on_top_and_resolves_bare_cli_fallback() {
    let dir = TempDir::new().unwrap();
    let hist_path = dir.path().join("history.json");
    let pdf_a = dir.path().join("alpha.pdf");
    let pdf_b = dir.path().join("beta doc.pdf");

    std::fs::write(&pdf_a, build_pdf(1, "Alpha")).unwrap();
    std::fs::write(&pdf_b, build_pdf(3, "Beta")).unwrap();

    // Empty history returns a clear error when running `mobi` with no file.
    let empty_err = resolve_last_opened_from_history(&hist_path).unwrap_err().to_string();
    assert!(empty_err.contains("history"), "got: {empty_err}");

    {
        let mut store = HistoryStore::load_or_create(&hist_path).unwrap();
        store.record_open(&pdf_a, Some("Alpha Title".into())).unwrap();
        store.record_open(&pdf_b, None).unwrap();
        // Re-opening alpha moves it back to index 0 without duplicating.
        store.record_open(&pdf_a, Some("Alpha Title".into())).unwrap();
    }

    let reloaded = HistoryStore::load_or_create(&hist_path).unwrap();
    assert_eq!(reloaded.entries().len(), 2);
    assert_eq!(reloaded.entries()[0].file_name, "alpha.pdf");
    assert_eq!(reloaded.entries()[1].file_name, "beta doc.pdf");

    let resolved = resolve_last_opened_from_history(&hist_path).unwrap();
    assert_eq!(resolved, std::fs::canonicalize(&pdf_a).unwrap());

    // If the top file is deleted, falls back to next existing entry.
    std::fs::remove_file(&pdf_a).unwrap();
    let fallback = resolve_last_opened_from_history(&hist_path).unwrap();
    assert_eq!(fallback, std::fs::canonicalize(&pdf_b).unwrap());
}

#[test]
fn pdf_engine_switches_documents_cleanly_in_place() {
    let dir = TempDir::new().unwrap();
    let pdf_a = dir.path().join("first.pdf");
    let pdf_b = dir.path().join("second.pdf");
    std::fs::write(&pdf_a, build_pdf(1, "First")).unwrap();
    std::fs::write(&pdf_b, build_pdf(4, "Second")).unwrap();

    let engine = PdfEngine::open(&pdf_a, 16).unwrap();
    assert_eq!(engine.metadata().unwrap().page_count, 1);

    let switched = engine.switch_document(pdf_b.clone()).unwrap();
    assert_eq!(switched.metadata.page_count, 4);
    assert_eq!(switched.metadata.file_name, "second.pdf");
    assert_eq!(engine.metadata().unwrap().page_count, 4);
}

#[test]
fn history_persists_reading_position_and_survives_reopen_and_rename() {
    let dir = TempDir::new().unwrap();
    let hist_path = dir.path().join("history.json");
    let pdf_a = dir.path().join("paper.pdf");
    let pdf_b = dir.path().join("other.pdf");
    let pdf_renamed = dir.path().join("paper-renamed.pdf");

    std::fs::write(&pdf_a, build_pdf(5, "Paper")).unwrap();
    std::fs::write(&pdf_b, build_pdf(2, "Other")).unwrap();
    let hash_a = Some("sha256-paper-abc".to_string());

    {
        let mut store = HistoryStore::load_or_create(&hist_path).unwrap();
        store
            .record_open_with_hash(&pdf_a, Some("Paper".into()), hash_a.clone())
            .unwrap();
        store
            .update_position(
                &pdf_a,
                hash_a.as_deref(),
                ReadingPosition {
                    page: 3,
                    y_ratio: 0.425,
                    x_ratio: 0.15,
                    zoom: 1.65,
                    fit_mode: "width".into(),
                },
            )
            .unwrap();

        // Open another document so paper.pdf moves down the MRU list, then reopen paper.pdf.
        store.record_open(&pdf_b, None).unwrap();
        store
            .record_open_with_hash(&pdf_a, Some("Paper".into()), hash_a.clone())
            .unwrap();
    }

    let reloaded = HistoryStore::load_or_create(&hist_path).unwrap();
    assert_eq!(reloaded.entries()[0].file_name, "paper.pdf");
    let restored = reloaded
        .get_position(&pdf_a, hash_a.as_deref())
        .expect("saved reading position should persist");
    assert_eq!(restored.page, 3);
    assert!((restored.y_ratio - 0.425).abs() < 1e-6);
    assert!((restored.x_ratio - 0.15).abs() < 1e-6);
    assert!((restored.zoom - 1.65).abs() < 1e-6);
    assert_eq!(restored.fit_mode, "width");

    // Rename pdf_a and confirm SHA-256 fallback preserves and updates the entry.
    std::fs::rename(&pdf_a, &pdf_renamed).unwrap();
    {
        let mut store = HistoryStore::load_or_create(&hist_path).unwrap();
        store
            .record_open_with_hash(&pdf_renamed, Some("Paper".into()), hash_a.clone())
            .unwrap();
        let after_rename = store
            .get_position(&pdf_renamed, hash_a.as_deref())
            .expect("hash fallback should preserve reading position across rename");
        assert_eq!(after_rename.page, 3);
        assert_eq!(store.entries().len(), 2);
        assert_eq!(store.entries()[0].file_name, "paper-renamed.pdf");

        // Verify bounds clamping on invalid values.
        store
            .update_position(
                &pdf_renamed,
                hash_a.as_deref(),
                ReadingPosition {
                    page: 2,
                    y_ratio: 1.5,
                    x_ratio: -0.2,
                    zoom: 50.0,
                    fit_mode: "bogus".into(),
                },
            )
            .unwrap();
        let clamped = store.get_position(&pdf_renamed, hash_a.as_deref()).unwrap();
        assert!((clamped.y_ratio - 1.0).abs() < 1e-6);
        assert!((clamped.x_ratio - 0.0).abs() < 1e-6);
        assert!((clamped.zoom - 10.0).abs() < 1e-6);
        assert_eq!(clamped.fit_mode, "none");
    }
}
