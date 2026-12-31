use std::time::Instant;

use mobi::pdf::{PdfEngine, renderer::render_page_rgba};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, Str};
use tempfile::TempDir;

fn build_dense_pdf(page_count: usize) -> Vec<u8> {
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
        // Vector grid + 45 dense lines of text per page
        content.set_line_width(0.5);
        for row in 0..45 {
            let y = 740.0 - (row as f32) * 15.0;
            content.begin_text();
            content.set_font(Name(b"F1"), 10.5);
            content.next_line(54.0, y);
            content.show(Str(
                format!(
                    "Page {} line {:02}: The quick brown fox jumps over the lazy dog while profiling PDF zoom latency.",
                    p + 1,
                    row + 1
                )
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

fn main() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("dense_20p.pdf");
    std::fs::write(&path, build_dense_pdf(20)).expect("write pdf");

    let t0 = Instant::now();
    let engine = PdfEngine::open(&path, 48).expect("open");
    let meta = engine.metadata().expect("meta");
    println!("open+meta (20 pages): {:?}", t0.elapsed());

    for &scale in &[1.0, 1.32, 1.75, 2.5, 3.5] {
        let gen_id = engine.bump_render_generation();
        let sz = &meta.page_sizes[0];

        let t_cold = Instant::now();
        let rendered = engine
            .render_page(0, scale, sz.width, sz.height, gen_id)
            .expect("cold render");
        let cold_dt = t_cold.elapsed();

        let t_hit = Instant::now();
        let _cached = engine
            .render_page(0, scale, sz.width, sz.height, gen_id)
            .expect("cache hit");
        let hit_dt = t_hit.elapsed();

        let t_clone = Instant::now();
        let _cloned = rendered.packed_rgba.as_ref().clone();
        let clone_dt = t_clone.elapsed();

        println!(
            "scale={scale:.2} ({}x{}, {:.2} MB) | cold={:?} | cache_hit={:?} | vec_clone={:?}",
            rendered.width,
            rendered.height,
            rendered.packed_rgba.len() as f64 / (1024.0 * 1024.0),
            cold_dt,
            hit_dt,
            clone_dt
        );
    }

    // Also measure direct Poppler+Cairo render_page_rgba breakdown
    let (doc, _) = mobi::pdf::document::open_poppler_document(&path).expect("poppler");
    let page = doc.page(0).expect("page 0");
    let t_direct = Instant::now();
    let _r = render_page_rgba(&page, 2.0).expect("direct");
    println!("direct render_page_rgba(2.0x): {:?}", t_direct.elapsed());

    // Measure rapid burst of 6 zoom steps across 3 visible pages (18 render requests)
    // simulating rapid '+' keypresses where only the final zoom level should finish.
    let t_burst = Instant::now();
    let mut handles = Vec::new();
    let mut last_gen = 0;
    for step in 1..=6 {
        let g = engine.bump_render_generation();
        last_gen = g;
        let sc = 1.0 + (step as f64) * 0.2;
        for (page_idx, sz) in meta.page_sizes.iter().enumerate().take(3) {
            let eng = engine.clone();
            let sz = sz.clone();
            handles.push(std::thread::spawn(move || {
                eng.render_page(page_idx, sc, sz.width, sz.height, g)
            }));
        }
    }
    let mut ok_count = 0usize;
    let mut cancelled_count = 0usize;
    for h in handles {
        match h.join().unwrap() {
            Ok(_) => ok_count += 1,
            Err(_) => cancelled_count += 1,
        }
    }
    println!(
        "rapid 6-step x 3-page burst (final gen={last_gen}): elapsed={:?}, completed={ok_count}, cancelled={cancelled_count}",
        t_burst.elapsed()
    );
}
