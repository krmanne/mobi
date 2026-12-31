use std::time::Instant;

use mobi::pdf::PdfEngine;
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use tempfile::TempDir;

fn build_pdf(page_count: usize, tag: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_id = Ref::new(3);

    pdf.catalog(catalog_id).pages(pages_id).finish();
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));

    let mut page_refs = Vec::with_capacity(page_count);
    let mut next_id = 10i32;

    for p in 0..page_count {
        let page_id = Ref::new(next_id);
        let content_id = Ref::new(next_id + 1);
        next_id += 2;
        page_refs.push(page_id);

        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, 612.0, 792.0));
        page.parent(pages_id);
        page.contents(content_id);
        page.resources().fonts().pair(Name(b"F1"), font_id);
        page.finish();

        let mut content = Content::new();
        for row in 0..35 {
            let y = 740.0 - (row as f32) * 18.0;
            content.begin_text();
            content.set_font(Name(b"F1"), 10.5);
            content.next_line(54.0, y);
            content.show(Str(
                format!("Page {} row {:02} {tag}: memory profiling line.", p + 1, row + 1)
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
    pdf.finish()
}

fn read_self_smaps() -> (f64, f64, f64) {
    let smaps = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let mut rss = 0.0;
    let mut pss = 0.0;
    let mut priv_dirty = 0.0;
    for line in smaps.lines() {
        if let Some(rest) = line.strip_prefix("Rss:") {
            rss = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("Pss:") {
            pss = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        } else if let Some(rest) = line.strip_prefix("Private_Dirty:") {
            priv_dirty = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        }
    }
    (rss / 1024.0, pss / 1024.0, priv_dirty / 1024.0)
}

fn report(label: &str, engine: &PdfEngine) {
    let (rss, pss, priv_dirty) = read_self_smaps();
    let cache_mb = engine.cache_bytes() as f64 / (1024.0 * 1024.0);
    println!("{label:<34} | RSS={rss:6.1} MB | PSS={pss:6.1} MB | PrivDirty={priv_dirty:6.1} MB | Cache={cache_mb:5.1} MB");
}

fn main() {
    let dir = TempDir::new().unwrap();
    let small_path = dir.path().join("small.pdf");
    let large_path = dir.path().join("large.pdf");
    std::fs::write(&small_path, build_pdf(1, "small")).unwrap();
    std::fs::write(&large_path, build_pdf(200, "large")).unwrap();

    let (r0, p0, pr0) = read_self_smaps();
    println!("Baseline before PdfEngine           | RSS={r0:6.1} MB | PSS={p0:6.1} MB | PrivDirty={pr0:6.1} MB");

    let small_engine = PdfEngine::open(&small_path, 40).unwrap();
    let _ = small_engine.outline().unwrap();
    let meta_s = small_engine.metadata().unwrap();
    let sz_s = &meta_s.page_sizes[0];
    let _ = small_engine.render_page(0, 1.5, sz_s.width, sz_s.height, 1).unwrap();
    report("Small PDF (1p, rendered)", &small_engine);
    drop(small_engine);

    let engine = PdfEngine::open(&large_path, 40).unwrap();
    let _ = engine.outline().unwrap();
    let meta = engine.metadata().unwrap();
    report("Large PDF (200p, outline+meta)", &engine);

    // Extensive scrolling across 80 pages + text/links extraction
    let t0 = Instant::now();
    for (p, sz) in meta.page_sizes.iter().enumerate().take(80) {
        let _ = engine.render_page(p, 1.5, sz.width, sz.height, 1).unwrap();
        let _ = engine.page_text_layout(p).unwrap();
        let _ = engine.page_links(p).unwrap();
    }
    report(&format!("After 80p scroll ({:?})", t0.elapsed()), &engine);

    // Rapid repeated zooming across 12 zoom steps (2x DPR simulation)
    let t1 = Instant::now();
    for step in 0..12 {
        let g = engine.bump_render_generation();
        let scale = 1.0 + (step as f64) * 0.22;
        for (p, sz) in meta.page_sizes.iter().enumerate().take(3) {
            let _ = engine.render_page(p, scale, sz.width, sz.height, g).unwrap();
        }
    }
    report(&format!("After 12x zoom ({:?})", t1.elapsed()), &engine);

    // Repeated live reloads (10 reloads)
    let t2 = Instant::now();
    for k in 0..10 {
        let tmp = dir.path().join(".large.tmp.pdf");
        std::fs::write(&tmp, build_pdf(200, &format!("reload_{k}"))).unwrap();
        std::fs::rename(&tmp, &large_path).unwrap();
        let outcome = engine.reload_from_disk().unwrap();
        let sz = &outcome.metadata.page_sizes[0];
        let g = engine.current_render_generation();
        let _ = engine.render_page(0, 1.5, sz.width, sz.height, g).unwrap();
        let _ = engine.page_links(0).unwrap();
    }
    report(&format!("After 10 reloads ({:?})", t2.elapsed()), &engine);
}
