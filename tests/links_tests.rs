use std::collections::HashSet;

use mobi::links::{
    HintInputResult, HintSession, LinkTarget, generate_hint_labels, validate_external_uri,
};
use mobi::pdf::PdfEngine;
use pdf_writer::{
    Content, Finish, Name, Pdf, Rect, Ref, Str,
    types::{ActionType, AnnotationType},
};
use tempfile::TempDir;

fn build_pdf_with_links() -> Vec<u8> {
    let mut pdf = Pdf::new();
    let catalog_id = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_id = Ref::new(3);
    let page1_id = Ref::new(4);
    let page2_id = Ref::new(5);
    let content1_id = Ref::new(6);
    let content2_id = Ref::new(7);

    let annot_https_id = Ref::new(10);
    let annot_mailto_id = Ref::new(11);
    let annot_internal_id = Ref::new(12);
    let annot_js_id = Ref::new(13);
    let annot_image_id = Ref::new(14);

    pdf.catalog(catalog_id).pages(pages_id).finish();
    pdf.type1_font(font_id).base_font(Name(b"Helvetica"));

    // Page 1: contains 5 link annotations (https, mailto, internal goto, unsafe javascript, image rect)
    {
        let mut p1 = pdf.page(page1_id);
        p1.media_box(Rect::new(0.0, 0.0, 612.0, 792.0));
        p1.parent(pages_id);
        p1.contents(content1_id);
        p1.resources().fonts().pair(Name(b"F1"), font_id);
        p1.annotations([
            annot_https_id,
            annot_mailto_id,
            annot_internal_id,
            annot_js_id,
            annot_image_id,
        ]);
        p1.finish();
    }

    {
        let mut p2 = pdf.page(page2_id);
        p2.media_box(Rect::new(0.0, 0.0, 612.0, 792.0));
        p2.parent(pages_id);
        p2.contents(content2_id);
        p2.resources().fonts().pair(Name(b"F1"), font_id);
        p2.finish();
    }

    let mut pages = pdf.pages(pages_id);
    pages.kids([page1_id, page2_id]);
    pages.count(2);
    pages.finish();

    let mut c1 = Content::new();
    c1.begin_text();
    c1.set_font(Name(b"F1"), 12.0);
    c1.next_line(72.0, 690.0);
    c1.show(Str(b"Click external link"));
    c1.end_text();
    pdf.stream(content1_id, &c1.finish());

    let mut c2 = Content::new();
    c2.begin_text();
    c2.set_font(Name(b"F1"), 12.0);
    c2.next_line(72.0, 700.0);
    c2.show(Str(b"Destination Page 2"));
    c2.end_text();
    pdf.stream(content2_id, &c2.finish());

    // 1. HTTPS text link at y=[680, 705] in PDF bottom-up space -> [87, 112] top-down
    {
        let mut a = pdf.annotation(annot_https_id);
        a.subtype(AnnotationType::Link);
        a.rect(Rect::new(72.0, 680.0, 220.0, 705.0));
        a.action()
            .action_type(ActionType::Uri)
            .uri(Str(b"https://example.org/docs"));
        a.finish();
    }

    // 2. mailto: link
    {
        let mut a = pdf.annotation(annot_mailto_id);
        a.subtype(AnnotationType::Link);
        a.rect(Rect::new(72.0, 640.0, 220.0, 660.0));
        a.action()
            .action_type(ActionType::Uri)
            .uri(Str(b"mailto:test@example.org"));
        a.finish();
    }

    // 3. Internal destination link to page 2
    {
        let mut a = pdf.annotation(annot_internal_id);
        a.subtype(AnnotationType::Link);
        a.rect(Rect::new(72.0, 600.0, 220.0, 620.0));
        let mut act = a.action();
        act.action_type(ActionType::GoTo);
        act.destination().page(page2_id).xyz(0.0, 700.0, None);
        act.finish();
        a.finish();
    }

    // 4. Dangerous javascript: URI (must be blocked by link extractor)
    {
        let mut a = pdf.annotation(annot_js_id);
        a.subtype(AnnotationType::Link);
        a.rect(Rect::new(72.0, 560.0, 220.0, 580.0));
        a.action()
            .action_type(ActionType::Uri)
            .uri(Str(b"javascript:alert(1)"));
        a.finish();
    }

    // 5. Image-area link (no underlying text, pure bounding rectangle)
    {
        let mut a = pdf.annotation(annot_image_id);
        a.subtype(AnnotationType::Link);
        a.rect(Rect::new(300.0, 400.0, 480.0, 520.0));
        a.action()
            .action_type(ActionType::Uri)
            .uri(Str(b"https://example.org/image-target"));
        a.finish();
    }

    pdf.finish()
}

#[test]
fn extracts_text_image_internal_links_and_blocks_unsafe_uris() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("links.pdf");
    std::fs::write(&pdf_path, build_pdf_with_links()).unwrap();

    let engine = PdfEngine::open(&pdf_path, 16).unwrap();
    let dto = engine.page_links(0).unwrap();

    // Expect 4 safe links (javascript: link must be excluded)
    assert_eq!(dto.links.len(), 4, "got links: {:?}", dto.links);

    let https_link = &dto.links[0];
    assert!((https_link.x1 - 72.0).abs() < 0.1);
    assert!((https_link.y1 - 87.0).abs() < 0.1);
    assert!((https_link.y2 - 112.0).abs() < 0.1);
    assert_eq!(
        https_link.target,
        LinkTarget::External {
            url: "https://example.org/docs".into()
        }
    );

    assert_eq!(
        dto.links[1].target,
        LinkTarget::External {
            url: "mailto:test@example.org".into()
        }
    );

    match &dto.links[2].target {
        LinkTarget::Internal { page, y_ratio } => {
            assert_eq!(*page, 1);
            assert!((*y_ratio - ((792.0 - 700.0) / 792.0)).abs() < 0.02);
        }
        other => panic!("expected internal link, got {other:?}"),
    }

    assert_eq!(
        dto.links[3].target,
        LinkTarget::External {
            url: "https://example.org/image-target".into()
        }
    );
    assert!((dto.links[3].x2 - dto.links[3].x1 - 180.0).abs() < 0.1);
    assert!((dto.links[3].y2 - dto.links[3].y1 - 120.0).abs() < 0.1);
}

#[test]
fn validates_external_uri_schemes_strictly() {
    assert!(validate_external_uri("https://rust-lang.org/learn").is_ok());
    assert!(validate_external_uri("http://localhost:8080/doc").is_ok());
    assert!(validate_external_uri("mailto:hello@example.com").is_ok());

    assert!(validate_external_uri("javascript:alert(1)").is_err());
    assert!(validate_external_uri("data:text/html,<script>alert(1)</script>").is_err());
    assert!(validate_external_uri("file:///etc/passwd").is_err());
    assert!(validate_external_uri("vbscript:msgbox(1)").is_err());
    assert!(validate_external_uri("   ").is_err());
}

#[test]
fn hint_generation_is_unique_prefix_free_and_scales_beyond_26_links() {
    let small = generate_hint_labels(3);
    assert_eq!(small, vec!["a", "s", "d"]);

    for count in [26usize, 27, 45, 120, 400] {
        let labels = generate_hint_labels(count);
        assert_eq!(labels.len(), count);
        let uniq: HashSet<&String> = labels.iter().collect();
        assert_eq!(uniq.len(), count, "labels must be unique for count={count}");

        // Verify prefix-free property: no label is a prefix of another.
        for (i, a) in labels.iter().enumerate() {
            assert!(a.chars().all(|c| c.is_ascii_lowercase()));
            for (j, b) in labels.iter().enumerate() {
                if i != j {
                    assert!(
                        !b.starts_with(a),
                        "prefix collision '{a}' vs '{b}' at count={count}"
                    );
                }
            }
        }
    }
}

#[test]
fn hint_session_selects_and_cancels_on_invalid_input() {
    let mut session = HintSession::from_count(3);
    assert_eq!(
        session.feed_char('s'),
        HintInputResult::Selected {
            index: 1,
            label: "s".into()
        }
    );

    let mut session2 = HintSession::from_count(3);
    assert_eq!(session2.feed_char('z'), HintInputResult::Cancelled);

    let mut session3 = HintSession::from_count(3);
    assert_eq!(session3.feed_char('+'), HintInputResult::Cancelled);

    // Multi-letter session (>26 links)
    let labels = generate_hint_labels(30);
    let last_label = labels[29].clone();
    assert_eq!(last_label.len(), 2);
    let mut multi = HintSession::from_count(30);
    let first = last_label.chars().next().unwrap();
    let second = last_label.chars().nth(1).unwrap();
    assert!(matches!(
        multi.feed_char(first),
        HintInputResult::Prefix { .. }
    ));
    assert_eq!(
        multi.feed_char(second),
        HintInputResult::Selected {
            index: 29,
            label: last_label
        }
    );
}
