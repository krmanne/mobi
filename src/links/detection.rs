use std::ffi::CStr;

use glib::translate::ToGlibPtr;
use poppler::ffi as pffi;
use serde::{Deserialize, Serialize};

use crate::links::navigation::validate_external_uri;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LinkTarget {
    Internal { page: usize, y_ratio: f64 },
    External { url: String },
    Named { name: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfLink {
    pub id: usize,
    pub page: usize,
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub target: LinkTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageLinksDto {
    pub page: usize,
    pub width: f64,
    pub height: f64,
    pub links: Vec<PdfLink>,
}

/// Extract interactive link annotations (text links, image links, etc.) from a PDF page.
/// Coordinates are converted from PDF user space (bottom-up) to top-down PDF points.
pub fn extract_page_links(
    doc: &poppler::Document,
    page: &poppler::Page,
    page_index: usize,
) -> PageLinksDto {
    let (page_w, page_h) = page.size();
    let mut links = Vec::new();

    unsafe {
        let list = pffi::poppler_page_get_link_mapping(page.to_glib_none().0);
        let mut cur = list;
        let mut id = 0usize;

        while !cur.is_null() {
            let mapping = (*cur).data as *const pffi::PopplerLinkMapping;
            if !mapping.is_null() {
                let area = (*mapping).area;
                let action = (*mapping).action;
                if let Some(target) = resolve_link_action(doc, action) {
                    let x1 = area.x1.min(area.x2).clamp(0.0, page_w);
                    let x2 = area.x1.max(area.x2).clamp(0.0, page_w);
                    let y1 = (page_h - area.y2.max(area.y1)).clamp(0.0, page_h);
                    let y2 = (page_h - area.y1.min(area.y2)).clamp(0.0, page_h);

                    if x2 - x1 > 0.5 && y2 - y1 > 0.5 {
                        links.push(PdfLink {
                            id,
                            page: page_index,
                            x1,
                            y1,
                            x2,
                            y2,
                            target,
                        });
                        id += 1;
                    }
                }
            }
            cur = (*cur).next;
        }

        if !list.is_null() {
            pffi::poppler_page_free_link_mapping(list);
        }
    }

    links.sort_by(|a, b| {
        a.y1.total_cmp(&b.y1)
            .then_with(|| a.x1.total_cmp(&b.x1))
    });
    for (idx, link) in links.iter_mut().enumerate() {
        link.id = idx;
    }

    PageLinksDto {
        page: page_index,
        width: page_w,
        height: page_h,
        links,
    }
}

unsafe fn resolve_link_action(
    doc: &poppler::Document,
    action: *mut pffi::PopplerAction,
) -> Option<LinkTarget> {
    if action.is_null() {
        return None;
    }

    let action_type = unsafe { (*action).type_ };
    match action_type {
        pffi::POPPLER_ACTION_GOTO_DEST => {
            let dest = unsafe { (*action).goto_dest.dest };
            unsafe { resolve_dest_target(doc, dest) }
        }
        pffi::POPPLER_ACTION_URI => {
            let uri_ptr = unsafe { (*action).uri.uri };
            if uri_ptr.is_null() {
                return None;
            }
            let raw = unsafe { CStr::from_ptr(uri_ptr).to_string_lossy() };
            validate_external_uri(&raw)
                .ok()
                .map(|url| LinkTarget::External { url })
        }
        pffi::POPPLER_ACTION_NAMED => {
            let name_ptr = unsafe { (*action).named.named_dest };
            if name_ptr.is_null() {
                return None;
            }
            let name = unsafe { CStr::from_ptr(name_ptr).to_string_lossy().trim().to_string() };
            if name.is_empty() {
                None
            } else {
                Some(LinkTarget::Named { name })
            }
        }
        // Explicitly reject JavaScript, Launch, and other unsafe/unsupported actions.
        _ => None,
    }
}

unsafe fn resolve_dest_target(
    doc: &poppler::Document,
    dest: *mut pffi::PopplerDest,
) -> Option<LinkTarget> {
    if dest.is_null() {
        return None;
    }

    if unsafe { (*dest).type_ } == pffi::POPPLER_DEST_NAMED {
        let ptr = unsafe { (*dest).named_dest };
        if ptr.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr(ptr).to_string_lossy() };
        let resolved = doc.find_dest(&name)?;
        let raw: *const pffi::PopplerDest = resolved.to_glib_none().0;
        return unsafe { dest_ptr_to_internal(doc, raw) };
    }

    unsafe { dest_ptr_to_internal(doc, dest) }
}

unsafe fn dest_ptr_to_internal(
    doc: &poppler::Document,
    dest: *const pffi::PopplerDest,
) -> Option<LinkTarget> {
    if dest.is_null() {
        return None;
    }
    let page_num = unsafe { (*dest).page_num };
    if page_num <= 0 {
        return None;
    }
    let total = doc.n_pages().max(1) as usize;
    let page = ((page_num - 1) as usize).min(total - 1);
    let y_ratio = if let Some(p) = doc.page(page as i32) {
        let (_, page_h) = p.size();
        let top = unsafe { (*dest).top };
        if page_h > 0.0 && top.is_finite() && top > 0.0 {
            ((page_h - top) / page_h).clamp(0.0, 1.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    Some(LinkTarget::Internal { page, y_ratio })
}
