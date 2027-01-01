use std::collections::HashMap;
use std::ffi::CStr;

use glib::translate::ToGlibPtr;
use poppler::ffi as pffi;
use serde::{Deserialize, Serialize};

/// Distinguishes native PDF outline metadata from heuristic heading detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutlineSource {
    PdfOutline,
    AutoDetected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutlineNode {
    pub title: String,
    pub page: usize,
    pub y_ratio: f64,
    pub level: usize,
    pub children: Vec<OutlineNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentOutline {
    pub source: OutlineSource,
    pub items: Vec<OutlineNode>,
}

/// Extract the PDF's native outline if present; otherwise fall back to
/// font/layout-based automatic heading detection.
pub fn extract_outline(doc: &poppler::Document) -> DocumentOutline {
    if let Some(native) = extract_native_outline_only(doc) {
        return native;
    }

    detect_headings_outline(doc)
}

/// Fast-path native PDF outline extraction (returns `None` if no embedded outline exists).
pub fn extract_native_outline_only(doc: &poppler::Document) -> Option<DocumentOutline> {
    let native = extract_native_outline(doc);
    if native.is_empty() {
        None
    } else {
        Some(DocumentOutline {
            source: OutlineSource::PdfOutline,
            items: native,
        })
    }
}

/// Run heuristic font/layout heading detection for documents without a native PDF outline.
pub fn detect_headings_outline(doc: &poppler::Document) -> DocumentOutline {
    let detected = detect_headings(doc);
    DocumentOutline {
        source: OutlineSource::AutoDetected,
        items: detected,
    }
}

fn extract_native_outline(doc: &poppler::Document) -> Vec<OutlineNode> {
    let raw_iter = unsafe { pffi::poppler_index_iter_new(doc.to_glib_none().0) };
    if raw_iter.is_null() {
        return Vec::new();
    }
    let nodes = unsafe { walk_index_iter(doc, raw_iter, 0) };
    unsafe { pffi::poppler_index_iter_free(raw_iter) };
    nodes
}

unsafe fn walk_index_iter(
    doc: &poppler::Document,
    iter: *mut pffi::PopplerIndexIter,
    level: usize,
) -> Vec<OutlineNode> {
    let mut result = Vec::new();
    if iter.is_null() {
        return result;
    }

    loop {
        let action = unsafe { pffi::poppler_index_iter_get_action(iter) };
        let mut node_opt = None;

        if !action.is_null() {
            let action_type = unsafe { (*action).type_ };
            let title = unsafe {
                let ptr = (*action).any.title;
                if ptr.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(ptr).to_string_lossy().trim().to_string()
                }
            };

            let (page, y_ratio) = if action_type == pffi::POPPLER_ACTION_GOTO_DEST {
                let dest = unsafe { (*action).goto_dest.dest };
                resolve_dest(doc, dest)
            } else {
                (0, 0.0)
            };

            if !title.is_empty() {
                node_opt = Some(OutlineNode {
                    title,
                    page,
                    y_ratio,
                    level,
                    children: Vec::new(),
                });
            }
            unsafe { pffi::poppler_action_free(action) };
        }

        let child_iter = unsafe { pffi::poppler_index_iter_get_child(iter) };
        let children = if !child_iter.is_null() {
            let c = unsafe { walk_index_iter(doc, child_iter, level + 1) };
            unsafe { pffi::poppler_index_iter_free(child_iter) };
            c
        } else {
            Vec::new()
        };

        if let Some(mut node) = node_opt {
            node.children = children;
            result.push(node);
        } else if !children.is_empty() {
            result.extend(children);
        }

        let has_next = unsafe { pffi::poppler_index_iter_next(iter) } != 0;
        if !has_next {
            break;
        }
    }

    result
}

fn resolve_dest(doc: &poppler::Document, dest: *mut pffi::PopplerDest) -> (usize, f64) {
    if dest.is_null() {
        return (0, 0.0);
    }
    unsafe {
        if (*dest).type_ == pffi::POPPLER_DEST_NAMED && !(*dest).named_dest.is_null() {
            let name = CStr::from_ptr((*dest).named_dest).to_string_lossy();
            if let Some(resolved) = doc.find_dest(&name) {
                let raw: *const pffi::PopplerDest = resolved.to_glib_none().0;
                return dest_to_page_and_y(doc, raw);
            }
        }
        dest_to_page_and_y(doc, dest)
    }
}

unsafe fn dest_to_page_and_y(doc: &poppler::Document, dest: *const pffi::PopplerDest) -> (usize, f64) {
    if dest.is_null() {
        return (0, 0.0);
    }
    let page_num = unsafe { (*dest).page_num };
    if page_num <= 0 {
        return (0, 0.0);
    }
    let page_idx = (page_num - 1) as usize;
    let total = doc.n_pages().max(1) as usize;
    let clamped = page_idx.min(total - 1);

    let y_ratio = if let Some(page) = doc.page(clamped as i32) {
        let (_, page_h) = page.size();
        let top = unsafe { (*dest).top };
        if page_h > 0.0 && top.is_finite() && top > 0.0 {
            ((page_h - top) / page_h).clamp(0.0, 1.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    (clamped, y_ratio)
}

#[derive(Debug, Clone)]
struct LineCandidate {
    page: usize,
    y_top: f64,
    y_ratio: f64,
    text: String,
    font_size: f64,
    is_bold: bool,
    word_count: usize,
}

#[derive(Debug, Clone)]
struct CharAttr {
    font_size: f64,
    is_bold: bool,
}

/// Heuristic heading detector used when a PDF lacks embedded outline metadata.
fn detect_headings(doc: &poppler::Document) -> Vec<OutlineNode> {
    let n_pages = doc.n_pages().max(0) as usize;
    if n_pages == 0 {
        return Vec::new();
    }

    // Cap analysis on huge documents so startup/reload remains fast.
    let scan_pages = n_pages.min(250);
    let mut size_histogram: HashMap<i32, usize> = HashMap::new();
    let mut lines: Vec<LineCandidate> = Vec::new();
    let mut edge_text_counts: HashMap<String, usize> = HashMap::new();

    for page_idx in 0..scan_pages {
        let Some(page) = doc.page(page_idx as i32) else {
            continue;
        };
        let (_, page_h) = page.size();
        if page_h <= 0.0 {
            continue;
        }

        let Some(text_gs) = page.text() else {
            continue;
        };
        let text = text_gs.as_str();
        if text.is_empty() {
            continue;
        }

        let layout = get_char_rects(&page);
        if layout.is_empty() {
            continue;
        }

        let char_attrs = extract_char_attrs(&page, text.chars().count());
        let page_lines = group_chars_into_lines(
            page_idx,
            page_h,
            text,
            &layout,
            &char_attrs,
            &mut size_histogram,
        );

        for line in page_lines {
            if line.y_ratio < 0.07 || line.y_ratio > 0.92 {
                *edge_text_counts.entry(line.text.clone()).or_insert(0) += 1;
            }
            // Skip storing long body-paragraph lines to avoid retaining thousands of Strings.
            if line.word_count <= 14 && line.text.len() <= 110 {
                lines.push(line);
            }
        }
    }

    if lines.is_empty() || size_histogram.is_empty() {
        return Vec::new();
    }

    // Most frequent character font size (in 0.5pt buckets) is the body text size.
    let body_bucket = size_histogram
        .iter()
        .max_by_key(|&(_, count)| *count)
        .map(|(&bucket, _)| bucket)
        .unwrap_or(20);
    let body_size = (body_bucket as f64) / 2.0;

    let mut candidates: Vec<LineCandidate> = Vec::new();
    for line in lines {
        if is_noise_line(&line, &edge_text_counts) {
            continue;
        }

        let ratio = if body_size > 0.0 {
            line.font_size / body_size
        } else {
            1.0
        };

        let looks_numbered = looks_like_numbered_heading(&line.text);
        let looks_all_caps = line.text.len() >= 4
            && line.text.len() <= 48
            && line.text.chars().any(|c| c.is_ascii_alphabetic())
            && line
                .text
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .all(|c| c.is_ascii_uppercase());

        let is_heading = if ratio >= 1.14 {
            line.word_count <= 14 && line.text.len() <= 110
        } else if line.is_bold && ratio >= 0.97 {
            line.word_count <= 10
                && line.text.len() <= 80
                && !line.text.ends_with('.')
                && (looks_numbered || looks_all_caps || line.word_count <= 7)
        } else if looks_numbered && ratio >= 0.97 {
            line.word_count <= 10 && line.text.len() <= 80
        } else {
            false
        };

        if is_heading {
            candidates.push(line);
        }
    }

    // Merge consecutive wrapped heading lines of matching style on the same page.
    let merged = merge_wrapped_headings(candidates);
    build_heading_tree(merged)
}

fn get_char_rects(page: &poppler::Page) -> Vec<pffi::PopplerRectangle> {
    unsafe {
        let mut rects_ptr: *mut pffi::PopplerRectangle = std::ptr::null_mut();
        let mut count: std::os::raw::c_uint = 0;
        let ok = pffi::poppler_page_get_text_layout(
            page.to_glib_none().0,
            &mut rects_ptr,
            &mut count,
        );
        if ok == 0 || rects_ptr.is_null() || count == 0 {
            return Vec::new();
        }
        let slice = std::slice::from_raw_parts(rects_ptr, count as usize);
        let out = slice.to_vec();
        glib::ffi::g_free(rects_ptr as glib::ffi::gpointer);
        out
    }
}

fn extract_char_attrs(page: &poppler::Page, char_len: usize) -> Vec<CharAttr> {
    let mut attrs = vec![
        CharAttr {
            font_size: 10.0,
            is_bold: false,
        };
        char_len
    ];

    unsafe {
        let list = pffi::poppler_page_get_text_attributes(page.to_glib_none().0);
        let mut cur = list;
        while !cur.is_null() {
            let ta = (*cur).data as *const pffi::PopplerTextAttributes;
            if !ta.is_null() {
                let font_name = if (*ta).font_name.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr((*ta).font_name)
                        .to_string_lossy()
                        .to_ascii_lowercase()
                };
                let is_bold = font_name.contains("bold")
                    || font_name.contains("black")
                    || font_name.contains("heavy")
                    || font_name.contains("demi")
                    || font_name.contains("semibold")
                    || font_name.contains("cmbx")
                    || font_name.contains("sfbx")
                    || font_name.contains("bx10");
                let font_size = (*ta).font_size;
                let start = ((*ta).start_index.max(0) as usize).min(char_len);
                let end = ((*ta).end_index.max(0) as usize + 1).min(char_len);
                for slot in &mut attrs[start..end] {
                    slot.font_size = font_size;
                    slot.is_bold = is_bold;
                }
            }
            cur = (*cur).next;
        }
        if !list.is_null() {
            pffi::poppler_page_free_text_attributes(list);
        }
    }

    attrs
}

fn group_chars_into_lines(
    page_idx: usize,
    page_h: f64,
    text: &str,
    rects: &[pffi::PopplerRectangle],
    attrs: &[CharAttr],
    histogram: &mut HashMap<i32, usize>,
) -> Vec<LineCandidate> {
    let mut lines: Vec<LineCandidate> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_y_sum = 0.0;
    let mut cur_y_min = f64::MAX;
    let mut cur_count = 0usize;
    let mut cur_font_max = 0.0f64;
    let mut cur_bold_chars = 0usize;
    let mut last_y = f64::NAN;

    let flush = |lines: &mut Vec<LineCandidate>,
                 cur_text: &mut String,
                 cur_y_min: &mut f64,
                 cur_count: &mut usize,
                 cur_font_max: &mut f64,
                 cur_bold_chars: &mut usize| {
        let trimmed = cur_text.trim();
        if !trimmed.is_empty() && *cur_count > 0 {
            let non_ws = trimmed.chars().filter(|c| !c.is_whitespace()).count().max(1);
            let is_bold = *cur_bold_chars * 2 >= non_ws;
            let word_count = trimmed.split_whitespace().count();
            lines.push(LineCandidate {
                page: page_idx,
                y_top: *cur_y_min,
                y_ratio: (*cur_y_min / page_h).clamp(0.0, 1.0),
                text: trimmed.to_string(),
                font_size: *cur_font_max,
                is_bold,
                word_count,
            });
        }
        cur_text.clear();
        *cur_y_min = f64::MAX;
        *cur_count = 0;
        *cur_font_max = 0.0;
        *cur_bold_chars = 0;
    };

    for (idx, ch) in text.chars().enumerate() {
        let rect = rects.get(idx);
        let attr = attrs.get(idx);

        if ch == '\n' || ch == '\r' {
            flush(
                &mut lines,
                &mut cur_text,
                &mut cur_y_min,
                &mut cur_count,
                &mut cur_font_max,
                &mut cur_bold_chars,
            );
            cur_y_sum = 0.0;
            last_y = f64::NAN;
            continue;
        }

        if let (Some(r), Some(a)) = (rect, attr) {
            if !ch.is_whitespace() && a.font_size > 1.0 {
                let bucket = (a.font_size * 2.0).round() as i32;
                *histogram.entry(bucket).or_insert(0) += 1;
            }

            let mid_y = (r.y1 + r.y2) * 0.5;
            if !last_y.is_nan() && (mid_y - last_y).abs() > (a.font_size.max(8.0) * 0.65) {
                flush(
                    &mut lines,
                    &mut cur_text,
                    &mut cur_y_min,
                    &mut cur_count,
                    &mut cur_font_max,
                    &mut cur_bold_chars,
                );
                cur_y_sum = 0.0;
            }

            if !ch.is_whitespace() {
                cur_y_min = cur_y_min.min(r.y1);
                cur_y_sum += mid_y;
                cur_count += 1;
                cur_font_max = cur_font_max.max(a.font_size);
                if a.is_bold {
                    cur_bold_chars += 1;
                }
                last_y = cur_y_sum / (cur_count as f64);
            }
        }

        cur_text.push(ch);
    }

    flush(
        &mut lines,
        &mut cur_text,
        &mut cur_y_min,
        &mut cur_count,
        &mut cur_font_max,
        &mut cur_bold_chars,
    );

    lines
}

fn is_noise_line(line: &LineCandidate, edge_text_counts: &HashMap<String, usize>) -> bool {
    let t = line.text.trim();
    if t.len() < 2 {
        return true;
    }
    if t.chars().all(|c| c.is_ascii_digit() || c == '/' || c == '-') {
        return true;
    }
    if !t.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }
    if (line.y_ratio < 0.07 || line.y_ratio > 0.92)
        && edge_text_counts.get(t).copied().unwrap_or(0) >= 3
    {
        return true;
    }
    false
}

fn looks_like_numbered_heading(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("chapter ")
        || lower.starts_with("section ")
        || lower.starts_with("appendix ")
        || lower.starts_with("part ")
    {
        return true;
    }
    let first = text.split_whitespace().next().unwrap_or("");
    let stripped = first.trim_end_matches('.');
    !stripped.is_empty()
        && stripped.len() <= 8
        && stripped.chars().all(|c| c.is_ascii_digit() || c == '.')
        && stripped.chars().any(|c| c.is_ascii_digit())
        && text.split_whitespace().nth(1).is_some()
}

fn merge_wrapped_headings(candidates: Vec<LineCandidate>) -> Vec<LineCandidate> {
    let mut out: Vec<LineCandidate> = Vec::new();
    for cand in candidates {
        if let Some(prev) = out.last_mut()
            && prev.page == cand.page
            && (prev.font_size - cand.font_size).abs() <= 0.6
            && prev.is_bold == cand.is_bold
            && (cand.y_top - prev.y_top) > 0.0
            && (cand.y_top - prev.y_top) <= prev.font_size * 1.9
            && !looks_like_numbered_heading(&cand.text)
            && prev.text.len() + cand.text.len() < 110
        {
            prev.text.push(' ');
            prev.text.push_str(&cand.text);
            prev.y_top = cand.y_top;
            prev.word_count += cand.word_count;
            continue;
        }
        out.push(cand);
    }
    out
}

fn build_heading_tree(candidates: Vec<LineCandidate>) -> Vec<OutlineNode> {
    if candidates.is_empty() {
        return Vec::new();
    }

    // Collect distinct heading tiers sorted largest/boldest first (up to 4 levels).
    let mut tiers: Vec<(i32, bool)> = candidates
        .iter()
        .map(|c| ((c.font_size * 2.0).round() as i32, c.is_bold))
        .collect();
    tiers.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    tiers.dedup();
    tiers.truncate(4);

    let flat: Vec<OutlineNode> = candidates
        .into_iter()
        .map(|c| {
            let key = ((c.font_size * 2.0).round() as i32, c.is_bold);
            let level = tiers
                .iter()
                .position(|&t| t == key)
                .unwrap_or_else(|| tiers.len().saturating_sub(1));
            OutlineNode {
                title: c.text,
                page: c.page,
                y_ratio: c.y_ratio,
                level,
                children: Vec::new(),
            }
        })
        .collect();

    nest_outline_nodes(flat)
}

fn nest_outline_nodes(flat: Vec<OutlineNode>) -> Vec<OutlineNode> {
    let mut roots: Vec<OutlineNode> = Vec::new();
    let mut stack: Vec<OutlineNode> = Vec::new();

    for node in flat {
        while let Some(top) = stack.last() {
            if top.level < node.level {
                break;
            }
            let popped = stack.pop().expect("non-empty stack");
            attach_popped(&mut stack, &mut roots, popped);
        }
        stack.push(node);
    }

    while let Some(popped) = stack.pop() {
        attach_popped(&mut stack, &mut roots, popped);
    }

    roots
}

fn attach_popped(stack: &mut [OutlineNode], roots: &mut Vec<OutlineNode>, node: OutlineNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        roots.push(node);
    }
}
