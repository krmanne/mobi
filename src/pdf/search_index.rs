use serde::Serialize;

use crate::pdf::annotations::{PageTextLayout, TopDownRect};

/// A single full-text match mapped back to PDF page coordinates.
#[derive(Debug, Clone, Serialize)]
pub struct SearchMatch {
    pub page: usize,
    pub snippet: String,
    pub y_ratio: f64,
    pub rects: Vec<TopDownRect>,
}

/// Normalize raw extracted page text: collapses whitespace runs and repairs
/// end-of-line hyphenation (e.g. `"algori-\nthm"` -> `"algorithm"`).
pub fn normalize_page_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let lines: Vec<&str> = raw.lines().collect();

    for (line_idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Check if this line ends with a soft hyphen separating two alphabetic fragments.
        let mut join_next_word = false;
        let effective = if let Some(prefix) = trimmed.strip_suffix('-')
            && prefix
                .chars()
                .last()
                .is_some_and(|c| c.is_alphabetic())
            && lines
                .get(line_idx + 1)
                .and_then(|next| next.trim_start().chars().next())
                .is_some_and(|c| c.is_alphabetic())
        {
            join_next_word = true;
            prefix
        } else {
            trimmed
        };

        let mut prev_space = out.is_empty() || out.ends_with(' ');
        for ch in effective.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
                prev_space = false;
            }
        }

        if !join_next_word && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }

    out.trim().to_string()
}

/// Contiguous lowercase normalized document text buffer with O(log P) page-range lookup.
#[derive(Debug, Clone, Default)]
pub struct FlatTextIndex {
    pub doc_generation: u64,
    pub flat_text: String,
    pub page_ranges: Vec<(usize, usize)>,
    pub indexed_pages: usize,
    pub total_pages: usize,
    pub complete: bool,
}

impl FlatTextIndex {
    pub fn reset(&mut self, doc_generation: u64, total_pages: usize) {
        self.doc_generation = doc_generation;
        self.flat_text.clear();
        self.page_ranges = vec![(0, 0); total_pages];
        self.indexed_pages = 0;
        self.total_pages = total_pages;
        self.complete = total_pages == 0;
    }

    /// Append one page's normalized text cleanly at `page_index == self.indexed_pages`.
    pub fn push_page_raw(&mut self, page_index: usize, raw_text: &str) {
        if page_index != self.indexed_pages || page_index >= self.page_ranges.len() {
            return;
        }
        let norm = normalize_page_text(raw_text);
        if !self.flat_text.is_empty() && !norm.is_empty() {
            self.flat_text.push(' ');
        }
        let start = self.flat_text.len();
        self.flat_text.push_str(&norm);
        let end = self.flat_text.len();
        self.page_ranges[page_index] = (start, end);
        self.indexed_pages += 1;
        if self.indexed_pages >= self.total_pages {
            self.complete = true;
        }
    }

    /// Resolve a byte offset within `flat_text` back to `page_index` via binary search.
    pub fn page_for_offset(&self, offset: usize) -> Option<usize> {
        let count = self.indexed_pages.min(self.page_ranges.len());
        if count == 0 {
            return None;
        }
        let slice = &self.page_ranges[..count];
        let mut lo = 0usize;
        let mut hi = slice.len() - 1;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let (s, e) = slice[mid];
            if offset < s {
                if mid == 0 {
                    return Some(0);
                }
                hi = mid - 1;
            } else if offset >= e {
                lo = mid + 1;
            } else {
                return Some(mid);
            }
        }
        Some(lo.min(count - 1))
    }

    /// Find matching page indices and short context snippets in the currently indexed buffer.
    pub fn search_indexed(&self, query: &str, max_results: usize) -> Vec<(usize, String)> {
        let norm_q = normalize_page_text(query);
        if norm_q.is_empty() || max_results == 0 {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut last_page = None;
        for (byte_idx, _) in self.flat_text.match_indices(&norm_q) {
            if let Some(page) = self.page_for_offset(byte_idx) {
                if last_page == Some(page) && results.len() >= max_results {
                    break;
                }
                let snippet = extract_snippet(&self.flat_text, byte_idx, norm_q.len());
                results.push((page, snippet));
                last_page = Some(page);
                if results.len() >= max_results {
                    break;
                }
            }
        }
        results
    }
}

/// Find approximate bounding rectangles & `y_ratio` inside a page's extracted layout.
pub fn locate_query_in_layout(layout: &PageTextLayout, norm_query: &str) -> (f64, Vec<TopDownRect>) {
    let words: Vec<&str> = norm_query.split_whitespace().collect();
    let Some(first) = words.first() else {
        return (0.0, Vec::new());
    };
    let mut rects = Vec::new();
    let mut best_y = None;

    for (i, sp) in layout.spans.iter().enumerate() {
        let low = sp.text.to_lowercase();
        if low.contains(first) {
            // Confirm consecutive spans if multi-word query.
            let multi_ok = words.iter().enumerate().all(|(offset, w)| {
                layout
                    .spans
                    .get(i + offset)
                    .is_some_and(|candidate| candidate.text.to_lowercase().contains(w))
            });
            if multi_ok {
                for offset in 0..words.len() {
                    if let Some(matched) = layout.spans.get(i + offset) {
                        let r = TopDownRect {
                            x1: matched.x1,
                            y1: matched.y1,
                            x2: matched.x2,
                            y2: matched.y2,
                        };
                        if best_y.is_none() {
                            best_y = Some((r.y1 / layout.height.max(1.0)).clamp(0.0, 1.0));
                        }
                        rects.push(r);
                    }
                }
                break;
            }
        }
    }

    (best_y.unwrap_or(0.0), rects)
}

fn extract_snippet(text: &str, match_start: usize, match_len: usize) -> String {
    let start = text[..match_start]
        .char_indices()
        .rev()
        .nth(28)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end = text[match_start + match_len..]
        .char_indices()
        .nth(36)
        .map(|(i, _)| match_start + match_len + i)
        .unwrap_or(text.len());
    text[start..end].trim().to_string()
}
