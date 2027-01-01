use glib::object::Cast;
use glib::translate::{FromGlibPtrFull, FromGlibPtrNone, ToGlibPtr};
use poppler::ffi as pffi;
use poppler::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::{MobiError, Result};
use crate::keybinds::HighlightColor;

/// Serializable metadata for a PDF highlight annotation displayed in the Highlights sidebar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HighlightDto {
    pub page: usize,
    pub highlight_index: usize,
    pub y_ratio: f64,
    pub color_name: String,
    pub color_hex: String,
    pub text: String,
}

/// Rectangle in top-down PDF points (`y = 0` at top of page).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TopDownRect {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextWordSpan {
    pub text: String,
    pub line_id: usize,
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageTextLayout {
    pub page: usize,
    pub width: f64,
    pub height: f64,
    pub spans: Vec<TextWordSpan>,
}

/// Extract selectable word spans with exact top-down PDF point bounding boxes.
pub fn extract_page_text_layout(page: &poppler::Page, page_index: usize) -> PageTextLayout {
    let (width, height) = page.size();
    let Some(text_gs) = page.text() else {
        return PageTextLayout {
            page: page_index,
            width,
            height,
            spans: Vec::new(),
        };
    };
    let text = text_gs.as_str();
    if text.is_empty() {
        return PageTextLayout {
            page: page_index,
            width,
            height,
            spans: Vec::new(),
        };
    }

    let char_rects = unsafe {
        let mut rects_ptr: *mut pffi::PopplerRectangle = std::ptr::null_mut();
        let mut count: std::os::raw::c_uint = 0;
        let ok = pffi::poppler_page_get_text_layout(
            page.to_glib_none().0,
            &mut rects_ptr,
            &mut count,
        );
        if ok == 0 || rects_ptr.is_null() || count == 0 {
            Vec::new()
        } else {
            let slice = std::slice::from_raw_parts(rects_ptr, count as usize);
            let out = slice.to_vec();
            glib::ffi::g_free(rects_ptr as glib::ffi::gpointer);
            out
        }
    };

    if char_rects.is_empty() {
        return PageTextLayout {
            page: page_index,
            width,
            height,
            spans: Vec::new(),
        };
    }

    let mut spans = Vec::new();
    let mut line_id = 0usize;
    let mut cur_word = String::new();
    let mut cur_rect: Option<TopDownRect> = None;
    let mut prev_mid_y = f64::NAN;

    let flush_word = |spans: &mut Vec<TextWordSpan>,
                      cur_word: &mut String,
                      cur_rect: &mut Option<TopDownRect>,
                      line_id: usize| {
        if let Some(r) = cur_rect.take()
            && !cur_word.is_empty()
        {
            spans.push(TextWordSpan {
                text: std::mem::take(cur_word),
                line_id,
                x1: r.x1,
                y1: r.y1,
                x2: r.x2,
                y2: r.y2,
            });
        } else {
            cur_word.clear();
        }
    };

    for (idx, ch) in text.chars().enumerate() {
        if ch == '\n' || ch == '\r' {
            flush_word(&mut spans, &mut cur_word, &mut cur_rect, line_id);
            line_id += 1;
            prev_mid_y = f64::NAN;
            continue;
        }

        let Some(r) = char_rects.get(idx) else {
            break;
        };

        if ch.is_whitespace() {
            flush_word(&mut spans, &mut cur_word, &mut cur_rect, line_id);
            continue;
        }

        let h = (r.y2 - r.y1).abs().max(4.0);
        let mid_y = (r.y1 + r.y2) * 0.5;
        if !prev_mid_y.is_nan() && (mid_y - prev_mid_y).abs() > h * 0.7 {
            flush_word(&mut spans, &mut cur_word, &mut cur_rect, line_id);
            line_id += 1;
        }
        prev_mid_y = mid_y;

        cur_word.push(ch);
        cur_rect = Some(match cur_rect {
            Some(existing) => TopDownRect {
                x1: existing.x1.min(r.x1),
                y1: existing.y1.min(r.y1),
                x2: existing.x2.max(r.x2),
                y2: existing.y2.max(r.y2),
            },
            None => TopDownRect {
                x1: r.x1,
                y1: r.y1,
                x2: r.x2,
                y2: r.y2,
            },
        });
    }

    flush_word(&mut spans, &mut cur_word, &mut cur_rect, line_id);

    PageTextLayout {
        page: page_index,
        width,
        height,
        spans,
    }
}

/// Add a persistent PDF highlight annotation to `page`.
/// `rects_topdown` are line rectangles in top-down PDF point coordinates.
pub fn add_highlight_to_page(
    doc: &poppler::Document,
    page: &poppler::Page,
    rects_topdown: &[TopDownRect],
    selected_text: &str,
    color: HighlightColor,
) -> Result<()> {
    if rects_topdown.is_empty() {
        return Err(MobiError::Pdf("no text selection rectangles provided".into()));
    }

    let (_, page_h) = page.size();
    let mut quads: Vec<pffi::PopplerQuadrilateral> = Vec::with_capacity(rects_topdown.len());
    let mut min_x = f64::MAX;
    let mut min_y = f64::MAX;
    let mut max_x = f64::MIN;
    let mut max_y = f64::MIN;

    for r in rects_topdown {
        let x1 = r.x1.min(r.x2);
        let x2 = r.x1.max(r.x2);
        // Convert top-down coordinates to PDF bottom-up user space.
        let y_bottom = (page_h - r.y2.max(r.y1)).clamp(0.0, page_h);
        let y_top = (page_h - r.y1.min(r.y2)).clamp(0.0, page_h);

        min_x = min_x.min(x1);
        min_y = min_y.min(y_bottom);
        max_x = max_x.max(x2);
        max_y = max_y.max(y_top);

        // Counterclockwise quad vertices in PDF user space (bottom-left -> bottom-right -> top-right -> top-left)
        // Poppler's text markup annotation converts PopplerQuadrilateral directly into PDF QuadPoints.
        quads.push(pffi::PopplerQuadrilateral {
            p1: pffi::PopplerPoint { x: x1, y: y_top },
            p2: pffi::PopplerPoint { x: x2, y: y_top },
            p3: pffi::PopplerPoint { x: x1, y: y_bottom },
            p4: pffi::PopplerPoint { x: x2, y: y_bottom },
        });
    }

    let mut bbox = pffi::PopplerRectangle {
        x1: min_x,
        y1: min_y,
        x2: max_x,
        y2: max_y,
    };

    let annot: poppler::Annot = unsafe {
        let g_array = glib::ffi::g_array_sized_new(
            0,
            0,
            std::mem::size_of::<pffi::PopplerQuadrilateral>() as u32,
            quads.len() as u32,
        );
        if g_array.is_null() {
            return Err(MobiError::Pdf("failed to allocate GArray for highlight".into()));
        }
        glib::ffi::g_array_append_vals(
            g_array,
            quads.as_ptr() as glib::ffi::gconstpointer,
            quads.len() as u32,
        );
        let raw_annot = pffi::poppler_annot_text_markup_new_highlight(
            doc.to_glib_none().0,
            &mut bbox,
            g_array,
        );
        glib::ffi::g_array_unref(g_array);
        if raw_annot.is_null() {
            return Err(MobiError::Pdf(
                "poppler_annot_text_markup_new_highlight returned null".into(),
            ));
        }
        poppler::Annot::from_glib_full(raw_annot)
    };

    let (rf, gf, bf) = color.rgb_f64();
    let mut p_color = poppler::Color::new();
    p_color.set_red((rf * 65535.0).round() as u16);
    p_color.set_green((gf * 65535.0).round() as u16);
    p_color.set_blue((bf * 65535.0).round() as u16);
    annot.set_color(Some(&p_color));

    if !selected_text.trim().is_empty() {
        annot.set_contents(selected_text.trim());
    }

    if let Some(markup) = annot.dynamic_cast_ref::<poppler::AnnotMarkup>() {
        markup.set_opacity(0.42);
    }

    page.add_annot(&annot);
    Ok(())
}

/// List all PDF highlight annotations across the document (both previously saved and unsaved).
pub fn list_document_highlights(doc: &poppler::Document) -> Vec<HighlightDto> {
    let n_pages = doc.n_pages().max(0) as usize;
    let mut out = Vec::new();

    for page_idx in 0..n_pages {
        let Some(page) = doc.page(page_idx as i32) else {
            continue;
        };
        let (page_w, page_h) = page.size();
        let mut page_highlights = Vec::new();

        unsafe {
            let list = pffi::poppler_page_get_annot_mapping(page.to_glib_none().0);
            let mut cur = list;
            let mut hl_idx = 0usize;

            while !cur.is_null() {
                let mapping = (*cur).data as *const pffi::PopplerAnnotMapping;
                if !mapping.is_null() && !(*mapping).annot.is_null() {
                    let annot = poppler::Annot::from_glib_none((*mapping).annot);
                    if annot.annot_type() == poppler::AnnotType::Highlight {
                        let area = (*mapping).area;
                        let top_y1 = (page_h - area.y2.max(area.y1)).clamp(0.0, page_h);
                        let top_y2 = (page_h - area.y1.min(area.y2)).clamp(0.0, page_h);
                        let y_ratio = if page_h > 0.0 {
                            (top_y1 / page_h).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };

                        let (color_name, color_hex) = describe_annot_color(annot.color());

                        let mut text = annot
                            .contents()
                            .map(|s| s.trim().to_string())
                            .unwrap_or_default();
                        if text.is_empty() {
                            let mut td = poppler::Rectangle::new();
                            td.set_x1(area.x1.min(area.x2).clamp(0.0, page_w));
                            td.set_x2(area.x1.max(area.x2).clamp(0.0, page_w));
                            td.set_y1(top_y1);
                            td.set_y2(top_y2);
                            if let Some(extracted) = page.text_for_area(&mut td) {
                                text = extracted.split_whitespace().collect::<Vec<_>>().join(" ");
                            }
                        }

                        page_highlights.push(HighlightDto {
                            page: page_idx,
                            highlight_index: hl_idx,
                            y_ratio,
                            color_name,
                            color_hex,
                            text,
                        });
                        hl_idx += 1;
                    }
                }
                cur = (*cur).next;
            }

            if !list.is_null() {
                pffi::poppler_page_free_annot_mapping(list);
            }
        }

        page_highlights.sort_by(|a, b| a.y_ratio.total_cmp(&b.y_ratio));
        out.extend(page_highlights);
    }

    out
}

/// Remove the `highlight_index`-th highlight annotation on `page`.
pub fn remove_highlight_from_page(page: &poppler::Page, highlight_index: usize) -> Result<bool> {
    let target_annot: Option<poppler::Annot> = unsafe {
        let list = pffi::poppler_page_get_annot_mapping(page.to_glib_none().0);
        let mut cur = list;
        let mut hl_idx = 0usize;
        let mut found = None;

        while !cur.is_null() {
            let mapping = (*cur).data as *const pffi::PopplerAnnotMapping;
            if !mapping.is_null() && !(*mapping).annot.is_null() {
                let annot = poppler::Annot::from_glib_none((*mapping).annot);
                if annot.annot_type() == poppler::AnnotType::Highlight {
                    if hl_idx == highlight_index {
                        found = Some(annot);
                        break;
                    }
                    hl_idx += 1;
                }
            }
            cur = (*cur).next;
        }

        if !list.is_null() {
            pffi::poppler_page_free_annot_mapping(list);
        }
        found
    };

    let Some(annot) = target_annot else {
        return Ok(false);
    };
    page.remove_annot(&annot);
    Ok(true)
}

fn describe_annot_color(color: Option<poppler::Color>) -> (String, String) {
    let Some(c) = color else {
        return ("yellow".into(), "#ffeb3b".into());
    };
    let r = (c.red() as f64 / 65535.0).clamp(0.0, 1.0);
    let g = (c.green() as f64 / 65535.0).clamp(0.0, 1.0);
    let b = (c.blue() as f64 / 65535.0).clamp(0.0, 1.0);
    let hex = format!(
        "#{:02x}{:02x}{:02x}",
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8
    );

    let candidates = [
        ("yellow", HighlightColor::Yellow.rgb_f64()),
        ("red", HighlightColor::Red.rgb_f64()),
        ("green", HighlightColor::Green.rgb_f64()),
        ("orange", HighlightColor::Orange.rgb_f64()),
        ("blue", HighlightColor::Blue.rgb_f64()),
    ];
    let mut best_name = "highlight";
    let mut best_dist = f64::MAX;
    for (name, (cr, cg, cb)) in candidates {
        let d = (r - cr).powi(2) + (g - cg).powi(2) + (b - cb).powi(2);
        if d < best_dist {
            best_dist = d;
            best_name = name;
        }
    }
    let label = if best_dist < 0.08 {
        best_name.to_string()
    } else {
        "highlight".to_string()
    };
    (label, hex)
}
