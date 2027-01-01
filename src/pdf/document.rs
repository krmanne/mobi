use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use lru::LruCache;
use serde::Serialize;

use crate::error::{MobiError, Result};
use crate::keybinds::HighlightColor;
use crate::links::{PageLinksDto, extract_page_links};
use crate::pdf::annotations::{
    HighlightDto, PageTextLayout, TopDownRect, add_highlight_to_page, extract_page_text_layout,
    list_document_highlights, remove_highlight_from_page,
};
use crate::pdf::outline::{
    DocumentOutline, OutlineSource, detect_headings_outline, extract_native_outline_only,
    extract_outline,
};
use crate::pdf::renderer::{
    RenderCacheKey, RenderedBmp, RenderedPage, render_page_bmp, render_page_rgba,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderFormat {
    Rgba = 0,
    Bmp = 1,
}

impl RenderFormat {
    fn tag(self) -> u8 {
        self as u8
    }
}

/// Yields valid page indices outward from `center` in alternating order:
/// `center`, `center - 1`, `center + 1`, `center - 2`, `center + 2`, ...
#[derive(Debug, Clone)]
pub struct CenterOutIter {
    center: usize,
    page_count: usize,
    radius: usize,
    emit_right: bool,
    yielded_center: bool,
}

impl CenterOutIter {
    pub fn new(center: usize, page_count: usize) -> Self {
        let clamped = if page_count == 0 {
            0
        } else {
            center.min(page_count - 1)
        };
        Self {
            center: clamped,
            page_count,
            radius: 1,
            emit_right: false,
            yielded_center: false,
        }
    }
}

impl Iterator for CenterOutIter {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.page_count == 0 {
            return None;
        }
        if !self.yielded_center {
            self.yielded_center = true;
            return Some(self.center);
        }
        loop {
            let left_ok = self.center >= self.radius;
            let right_ok = self.center + self.radius < self.page_count;
            if !left_ok && !right_ok {
                return None;
            }
            if !self.emit_right {
                self.emit_right = true;
                if left_ok {
                    return Some(self.center - self.radius);
                }
            } else {
                self.emit_right = false;
                let r = self.radius;
                self.radius += 1;
                if right_ok {
                    return Some(self.center + r);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PageSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentMetadata {
    pub file_path: String,
    pub file_name: String,
    pub title: Option<String>,
    pub page_count: usize,
    pub page_sizes: Vec<PageSize>,
    pub content_hash: String,
    pub generation: u64,
    pub has_unsaved_changes: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReloadOutcome {
    pub metadata: DocumentMetadata,
    pub outline: DocumentOutline,
}

#[derive(Debug, Clone)]
enum CachedBitmap {
    Rgba(Arc<RenderedPage>),
    Bmp(Arc<RenderedBmp>),
}

impl CachedBitmap {
    fn byte_len(&self) -> usize {
        match self {
            Self::Rgba(p) => p.packed_rgba.len(),
            Self::Bmp(b) => b.bytes.len(),
        }
    }
}

/// LRU render cache bounded by both entry count and total byte footprint.
pub struct BoundedRenderCache {
    lru: LruCache<(RenderCacheKey, u8), CachedBitmap>,
    total_bytes: usize,
    max_bytes: usize,
    evicted_since_trim: usize,
}

impl BoundedRenderCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        let cap = NonZeroUsize::new(max_entries.max(8)).expect("non-zero cache capacity");
        Self {
            lru: LruCache::new(cap),
            total_bytes: 0,
            max_bytes: max_bytes.max(16 * 1024 * 1024),
            evicted_since_trim: 0,
        }
    }

    pub fn get(&mut self, key: &RenderCacheKey) -> Option<Arc<RenderedPage>> {
        match self.lru.get(&(*key, 0)) {
            Some(CachedBitmap::Rgba(p)) => Some(Arc::clone(p)),
            _ => None,
        }
    }

    pub fn put(&mut self, key: RenderCacheKey, value: Arc<RenderedPage>) {
        self.put_inner((key, 0), CachedBitmap::Rgba(value));
    }

    pub fn get_bmp(&mut self, key: &RenderCacheKey) -> Option<Arc<RenderedBmp>> {
        match self.lru.get(&(*key, 1)) {
            Some(CachedBitmap::Bmp(b)) => Some(Arc::clone(b)),
            _ => None,
        }
    }

    pub fn put_bmp(&mut self, key: RenderCacheKey, value: Arc<RenderedBmp>) {
        self.put_inner((key, 1), CachedBitmap::Bmp(value));
    }

    fn put_inner(&mut self, full_key: (RenderCacheKey, u8), value: CachedBitmap) {
        let entry_bytes = value.byte_len();
        if entry_bytes > self.max_bytes {
            return;
        }
        if let Some(prev) = self.lru.pop(&full_key) {
            let freed = prev.byte_len();
            self.total_bytes = self.total_bytes.saturating_sub(freed);
            self.evicted_since_trim += freed;
        }
        while self.total_bytes + entry_bytes > self.max_bytes {
            let Some((_, evicted)) = self.lru.pop_lru() else {
                break;
            };
            let freed = evicted.byte_len();
            self.total_bytes = self.total_bytes.saturating_sub(freed);
            self.evicted_since_trim += freed;
        }
        if let Some((_, displaced)) = self.lru.push(full_key, value) {
            let freed = displaced.byte_len();
            self.total_bytes = self.total_bytes.saturating_sub(freed);
            self.evicted_since_trim += freed;
        }
        self.total_bytes += entry_bytes;
        if self.evicted_since_trim >= 16 * 1024 * 1024 {
            self.evicted_since_trim = 0;
            trim_os_heap();
        }
    }

    pub fn clear(&mut self) {
        self.lru.clear();
        self.total_bytes = 0;
        self.evicted_since_trim = 0;
    }

    pub fn invalidate_page(&mut self, page_index: usize) {
        let keys: Vec<(RenderCacheKey, u8)> = self
            .lru
            .iter()
            .filter_map(|(k, _)| {
                if k.0.page_index == page_index {
                    Some(*k)
                } else {
                    None
                }
            })
            .collect();
        for k in keys {
            if let Some(removed) = self.lru.pop(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.byte_len());
            }
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn contains(&self, key: &RenderCacheKey, format: RenderFormat) -> bool {
        self.lru.contains(&(*key, format.tag()))
    }
}

/// Zero-copy shared backing buffer passed to `glib::Bytes::from_owned`.
#[derive(Clone)]
struct SharedPdfBytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedPdfBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

struct PdfSnapshot {
    doc_generation: u64,
    snapshot_version: u64,
    bytes: Arc<Vec<u8>>,
    page_sizes: Vec<PageSize>,
    dirty_pages: HashSet<usize>,
}

enum ControlCommand {
    GetMetadata {
        reply: mpsc::Sender<Result<DocumentMetadata>>,
    },
    GetOutline {
        reply: mpsc::Sender<Result<DocumentOutline>>,
    },
    GetNativeOutlineFast {
        reply: mpsc::Sender<Result<(DocumentOutline, bool)>>,
    },
    AddHighlight {
        page_index: usize,
        rects: Vec<TopDownRect>,
        selected_text: String,
        color: HighlightColor,
        reply: mpsc::Sender<Result<bool>>,
    },
    ListHighlights {
        reply: mpsc::Sender<Result<Vec<HighlightDto>>>,
    },
    RemoveHighlight {
        page_index: usize,
        highlight_index: usize,
        reply: mpsc::Sender<Result<bool>>,
    },
    SaveDocument {
        reply: mpsc::Sender<Result<DocumentMetadata>>,
    },
    DiscardUnsaved {
        reply: mpsc::Sender<Result<ReloadOutcome>>,
    },
    ReloadFromDisk {
        reply: mpsc::Sender<Result<ReloadOutcome>>,
    },
    SwitchDocument {
        new_path: PathBuf,
        reply: mpsc::Sender<Result<ReloadOutcome>>,
    },
    HasUnsavedChanges {
        reply: mpsc::Sender<bool>,
    },
}

enum QueryCommand {
    GetPageTextLayout {
        page_index: usize,
        reply: mpsc::Sender<Result<PageTextLayout>>,
    },
    GetPageLinks {
        page_index: usize,
        reply: mpsc::Sender<Result<PageLinksDto>>,
    },
    DetectAutoOutline {
        reply: Box<dyn FnOnce(DocumentOutline) + Send>,
    },
}

impl QueryCommand {
    fn dirty_page(&self) -> Option<usize> {
        match self {
            Self::GetPageTextLayout { page_index, .. } | Self::GetPageLinks { page_index, .. } => {
                Some(*page_index)
            }
            Self::DetectAutoOutline { .. } => None,
        }
    }
}

enum RenderReply {
    Rgba(mpsc::Sender<Result<RenderedPage>>),
    RgbaCb(Box<dyn FnOnce(Result<RenderedPage>) + Send>),
    Bmp(Box<dyn FnOnce(Result<RenderedBmp>) + Send>),
}

impl RenderReply {
    fn format_tag(&self) -> u8 {
        match self {
            Self::Rgba(_) | Self::RgbaCb(_) => 0,
            Self::Bmp(_) => 1,
        }
    }

    fn send_stale(self) {
        match self {
            Self::Rgba(tx) => {
                let _ = tx.send(Err(MobiError::Pdf("stale render cancelled".into())));
            }
            Self::RgbaCb(cb) => {
                cb(Err(MobiError::Pdf("stale render cancelled".into())));
            }
            Self::Bmp(cb) => {
                cb(Err(MobiError::Pdf("stale render cancelled".into())));
            }
        }
    }
}

type InFlightKey = (u64, usize, u32, u32, u8);

struct QueuedRender {
    seq: u64,
    priority: u8,
    request_gen: u64,
    focus_gen: u64,
    doc_generation: u64,
    page_index: usize,
    scale: f64,
    key: InFlightKey,
    waiters: Vec<RenderReply>,
}

struct CenterOutSession {
    focus_gen: u64,
    doc_generation: u64,
    request_gen: u64,
    center_page: usize,
    scale: f64,
    scale_micros: u64,
    format: RenderFormat,
    page_sizes: Vec<PageSize>,
    iter: CenterOutIter,
    deferred_dirty: VecDeque<usize>,
    remaining_pages: usize,
}

impl CenterOutSession {
    fn next_candidate(&mut self, allow_dirty: bool, dirty_pages: &HashSet<usize>) -> Option<usize> {
        if allow_dirty
            && let Some(p) = self.deferred_dirty.pop_front()
        {
            return Some(p);
        }
        while self.remaining_pages > 0 {
            let p = self.iter.next()?;
            self.remaining_pages -= 1;
            if !allow_dirty && dirty_pages.contains(&p) {
                self.deferred_dirty.push_back(p);
                continue;
            }
            return Some(p);
        }
        None
    }
}

enum PrimaryTask {
    Control(ControlCommand),
    Render(QueuedRender),
    Query(QueryCommand),
}

enum PoolTask {
    Render(QueuedRender),
    Query(QueryCommand),
}

struct WorkQueueState {
    control: VecDeque<ControlCommand>,
    renders: Vec<QueuedRender>,
    queries: VecDeque<QueryCommand>,
    in_flight: HashMap<InFlightKey, Vec<RenderReply>>,
    center_out: Option<CenterOutSession>,
    center_page: usize,
    focus_gen: u64,
    closed: bool,
    seq: u64,
}

struct WorkQueue {
    state: Mutex<WorkQueueState>,
    cv: Condvar,
}

struct RenderFocusRequest {
    center_page: usize,
    scale: f64,
    request_gen: u64,
    doc_generation: u64,
    page_sizes: Vec<PageSize>,
    cache_max_bytes: usize,
    format: RenderFormat,
}

impl WorkQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(WorkQueueState {
                control: VecDeque::new(),
                renders: Vec::new(),
                queries: VecDeque::new(),
                in_flight: HashMap::new(),
                center_out: None,
                center_page: 0,
                focus_gen: 1,
                closed: false,
                seq: 0,
            }),
            cv: Condvar::new(),
        }
    }

    fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.closed = true;
            guard.center_out = None;
            for r in guard.renders.drain(..) {
                for w in r.waiters {
                    w.send_stale();
                }
            }
            for (_, waiters) in guard.in_flight.drain() {
                for w in waiters {
                    w.send_stale();
                }
            }
            self.cv.notify_all();
        }
    }

    fn clear_center_out(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.focus_gen += 1;
            guard.center_out = None;
            let focus_gen = guard.focus_gen;
            Self::prune_obsolete_prefetch_locked(&mut guard.renders, focus_gen);
        }
    }

    fn current_focus_gen(&self) -> u64 {
        self.state.lock().map(|g| g.focus_gen).unwrap_or(0)
    }

    fn take_in_flight_waiters(&self, key: &InFlightKey) -> Vec<RenderReply> {
        self.state
            .lock()
            .ok()
            .and_then(|mut g| g.in_flight.remove(key))
            .unwrap_or_default()
    }

    fn set_render_focus(&self, req: RenderFocusRequest) {
        let RenderFocusRequest {
            center_page,
            scale,
            request_gen,
            doc_generation,
            page_sizes,
            cache_max_bytes,
            format,
        } = req;
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if guard.closed || page_sizes.is_empty() {
            return;
        }
        let clamped_center = center_page.min(page_sizes.len() - 1);
        let scale_micros = (scale * 1_000_000.0).round().max(1.0) as u64;
        if let Some(cur) = &guard.center_out
            && cur.doc_generation == doc_generation
            && cur.center_page == clamped_center
            && cur.scale_micros == scale_micros
            && cur.request_gen == request_gen
            && cur.format == format
        {
            return;
        }

        guard.focus_gen += 1;
        guard.center_page = clamped_center;
        let new_focus_gen = guard.focus_gen;
        Self::prune_obsolete_prefetch_locked(&mut guard.renders, new_focus_gen);

        let center_sz = &page_sizes[clamped_center];
        let w = ((center_sz.width * scale).round() as usize).clamp(1, 8192);
        let h = ((center_sz.height * scale).round() as usize).clamp(1, 8192);
        let est_bytes = w * h * 4 + 64;
        let max_focus_pages = ((cache_max_bytes * 3 / 4) / est_bytes.max(1)).clamp(1, page_sizes.len());

        guard.center_out = Some(CenterOutSession {
            focus_gen: new_focus_gen,
            doc_generation,
            request_gen,
            center_page: clamped_center,
            scale,
            scale_micros,
            format,
            iter: CenterOutIter::new(clamped_center, page_sizes.len()),
            page_sizes,
            deferred_dirty: VecDeque::new(),
            remaining_pages: max_focus_pages,
        });
        self.cv.notify_all();
    }

    fn push_control(&self, cmd: ControlCommand) -> Result<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| MobiError::Internal("PDF queue lock poisoned".into()))?;
        if guard.closed {
            return Err(MobiError::Internal("PDF worker closed".into()));
        }
        guard.control.push_back(cmd);
        self.cv.notify_all();
        Ok(())
    }

    fn push_query(&self, cmd: QueryCommand) -> Result<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| MobiError::Internal("PDF queue lock poisoned".into()))?;
        if guard.closed {
            return Err(MobiError::Internal("PDF worker closed".into()));
        }
        guard.queries.push_back(cmd);
        self.cv.notify_all();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn push_render(
        &self,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        request_gen: u64,
        doc_generation: u64,
        priority: u8,
        latest_gen: u64,
        reply: RenderReply,
    ) -> Result<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| MobiError::Internal("PDF queue lock poisoned".into()))?;
        if guard.closed {
            return Err(MobiError::Internal("PDF worker closed".into()));
        }
        if request_gen != 0 && request_gen < latest_gen {
            reply.send_stale();
            return Ok(());
        }

        Self::prune_stale_locked(&mut guard.renders, latest_gen);

        let cache_key = make_cache_key(doc_generation, page_index, pt_w, pt_h, scale);
        let fmt_tag = reply.format_tag();
        let flight_key: InFlightKey = (
            cache_key.doc_generation,
            cache_key.page_index,
            cache_key.width_px,
            cache_key.height_px,
            fmt_tag,
        );

        // Coalesce if an identical render is already in-flight on a worker.
        if let Some(waiters) = guard.in_flight.get_mut(&flight_key) {
            waiters.push(reply);
            return Ok(());
        }

        // Coalesce or replace queued renders for the same page and format.
        if let Some(existing) = guard
            .renders
            .iter_mut()
            .find(|item| item.key == flight_key)
        {
            existing.priority = existing.priority.min(priority);
            existing.request_gen = existing.request_gen.max(request_gen);
            existing.waiters.push(reply);
            self.cv.notify_all();
            return Ok(());
        }

        let mut i = 0;
        while i < guard.renders.len() {
            let item = &guard.renders[i];
            if item.page_index == page_index
                && item.key.4 == fmt_tag
                && item.request_gen <= request_gen
            {
                let displaced = guard.renders.swap_remove(i);
                for w in displaced.waiters {
                    w.send_stale();
                }
            } else {
                i += 1;
            }
        }

        let seq = guard.seq;
        guard.seq += 1;
        let focus_gen = guard.focus_gen;
        guard.renders.push(QueuedRender {
            seq,
            priority,
            request_gen,
            focus_gen,
            doc_generation,
            page_index,
            scale,
            key: flight_key,
            waiters: vec![reply],
        });
        self.cv.notify_all();
        Ok(())
    }

    fn prune_stale(&self, latest_gen: u64) {
        if let Ok(mut guard) = self.state.lock() {
            Self::prune_stale_locked(&mut guard.renders, latest_gen);
            if let Some(cur) = &guard.center_out
                && cur.request_gen != 0
                && cur.request_gen < latest_gen
            {
                guard.center_out = None;
            }
        }
    }

    fn prune_stale_locked(renders: &mut Vec<QueuedRender>, latest_gen: u64) {
        let mut i = 0;
        while i < renders.len() {
            if renders[i].request_gen != 0 && renders[i].request_gen < latest_gen {
                let stale = renders.swap_remove(i);
                for w in stale.waiters {
                    w.send_stale();
                }
            } else {
                i += 1;
            }
        }
    }

    fn prune_obsolete_prefetch_locked(renders: &mut Vec<QueuedRender>, current_focus_gen: u64) {
        let mut i = 0;
        while i < renders.len() {
            let item = &renders[i];
            if item.priority >= 2 && item.waiters.is_empty() && item.focus_gen < current_focus_gen {
                let obsolete = renders.swap_remove(i);
                for w in obsolete.waiters {
                    w.send_stale();
                }
            } else {
                i += 1;
            }
        }
    }

    fn pick_best_render(
        renders: &mut Vec<QueuedRender>,
        center_page: usize,
        max_priority: u8,
        dirty_pages: Option<&HashSet<usize>>,
        required_doc_gen: Option<u64>,
    ) -> Option<QueuedRender> {
        let best_idx = renders
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                if item.priority > max_priority {
                    return false;
                }
                if let Some(dirty) = dirty_pages
                    && dirty.contains(&item.page_index)
                {
                    return false;
                }
                if let Some(doc_gen) = required_doc_gen
                    && item.doc_generation != doc_gen
                {
                    return false;
                }
                true
            })
            .min_by(|(_, a), (_, b)| {
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| {
                        a.page_index
                            .abs_diff(center_page)
                            .cmp(&b.page_index.abs_diff(center_page))
                    })
                    .then_with(|| (a.page_index > center_page).cmp(&(b.page_index > center_page)))
                    .then_with(|| b.request_gen.cmp(&a.request_gen))
                    .then_with(|| a.seq.cmp(&b.seq))
            })
            .map(|(idx, _)| idx)?;
        Some(renders.swap_remove(best_idx))
    }

    fn pop_next_center_out_locked(
        guard: &mut WorkQueueState,
        cache: &Mutex<BoundedRenderCache>,
        allow_dirty: bool,
        dirty_pages: &HashSet<usize>,
        current_doc_gen: u64,
        latest_render_gen: u64,
        max_radius: Option<usize>,
    ) -> Option<QueuedRender> {
        let session = guard.center_out.as_mut()?;
        if session.doc_generation != current_doc_gen
            || (session.request_gen != 0 && session.request_gen < latest_render_gen)
        {
            guard.center_out = None;
            return None;
        }

        loop {
            if let Some(limit) = max_radius
                && !session.deferred_dirty.front().is_some_and(|p| p.abs_diff(session.center_page) <= limit)
                && session.iter.radius > limit
                && session.iter.yielded_center
            {
                return None;
            }
            let Some(page_index) = session.next_candidate(allow_dirty, dirty_pages) else {
                if allow_dirty || session.deferred_dirty.is_empty() {
                    guard.center_out = None;
                }
                return None;
            };
            let sz = session
                .page_sizes
                .get(page_index)
                .cloned()
                .unwrap_or(PageSize {
                    width: 612.0,
                    height: 792.0,
                });
            let cache_key = make_cache_key(
                session.doc_generation,
                page_index,
                sz.width,
                sz.height,
                session.scale,
            );
            let flight_key: InFlightKey = (
                cache_key.doc_generation,
                cache_key.page_index,
                cache_key.width_px,
                cache_key.height_px,
                session.format.tag(),
            );

            if let Ok(c) = cache.lock()
                && c.contains(&cache_key, session.format)
            {
                continue;
            }
            if guard.in_flight.contains_key(&flight_key)
                || guard.renders.iter().any(|r| r.key == flight_key)
            {
                continue;
            }

            let seq = guard.seq;
            guard.seq += 1;
            let dist = page_index.abs_diff(session.center_page);
            let prio = if dist <= 1 { 2 } else { 3 };
            return Some(QueuedRender {
                seq,
                priority: prio,
                request_gen: session.request_gen,
                focus_gen: session.focus_gen,
                doc_generation: session.doc_generation,
                page_index,
                scale: session.scale,
                key: flight_key,
                waiters: Vec::new(),
            });
        }
    }

    fn pop_next_primary(
        &self,
        render_generation: &AtomicU64,
        snapshot: &Mutex<PdfSnapshot>,
        cache: &Mutex<BoundedRenderCache>,
    ) -> Option<PrimaryTask> {
        let mut guard = self.state.lock().ok()?;
        loop {
            if let Some(cmd) = guard.control.pop_front() {
                return Some(PrimaryTask::Control(cmd));
            }

            let latest_gen = render_generation.load(Ordering::SeqCst);
            Self::prune_stale_locked(&mut guard.renders, latest_gen);
            let center_page = guard.center_page;
            let (doc_gen, dirty_pages) = snapshot
                .lock()
                .map(|s| (s.doc_generation, s.dirty_pages.clone()))
                .unwrap_or_default();

            if let Some(render) = Self::pick_best_render(&mut guard.renders, center_page, 1, None, None) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PrimaryTask::Render(render));
            }

            if let Some(render) = Self::pick_best_render(&mut guard.renders, center_page, 2, None, None) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PrimaryTask::Render(render));
            }

            if let Some(render) = Self::pop_next_center_out_locked(
                &mut guard,
                cache,
                true,
                &dirty_pages,
                doc_gen,
                latest_gen,
                Some(1),
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PrimaryTask::Render(render));
            }

            if let Some(query) = guard.queries.pop_front() {
                return Some(PrimaryTask::Query(query));
            }

            if let Some(render) = Self::pick_best_render(&mut guard.renders, center_page, u8::MAX, None, None) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PrimaryTask::Render(render));
            }

            if let Some(render) = Self::pop_next_center_out_locked(
                &mut guard,
                cache,
                true,
                &dirty_pages,
                doc_gen,
                latest_gen,
                None,
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PrimaryTask::Render(render));
            }

            if guard.closed {
                return None;
            }
            guard = self.cv.wait(guard).ok()?;
        }
    }

    fn pop_next_pool(
        &self,
        render_generation: &AtomicU64,
        snapshot: &Mutex<PdfSnapshot>,
        cache: &Mutex<BoundedRenderCache>,
    ) -> Option<PoolTask> {
        let mut guard = self.state.lock().ok()?;
        loop {
            let latest_gen = render_generation.load(Ordering::SeqCst);
            Self::prune_stale_locked(&mut guard.renders, latest_gen);
            let center_page = guard.center_page;

            let (doc_gen, dirty_pages) = snapshot
                .lock()
                .map(|s| (s.doc_generation, s.dirty_pages.clone()))
                .unwrap_or_default();

            if let Some(render) = Self::pick_best_render(
                &mut guard.renders,
                center_page,
                1,
                Some(&dirty_pages),
                Some(doc_gen),
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PoolTask::Render(render));
            }

            if let Some(render) = Self::pick_best_render(
                &mut guard.renders,
                center_page,
                2,
                Some(&dirty_pages),
                Some(doc_gen),
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PoolTask::Render(render));
            }

            if let Some(render) = Self::pop_next_center_out_locked(
                &mut guard,
                cache,
                false,
                &dirty_pages,
                doc_gen,
                latest_gen,
                Some(1),
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PoolTask::Render(render));
            }

            // Only pop read-only queries after foreground/adjacent bitmaps so text/links never stall rendering.
            if !guard.renders.iter().any(|r| r.priority <= 2)
                && let Some(pos) = guard.queries.iter().position(|q| match q.dirty_page() {
                    Some(p) => !dirty_pages.contains(&p),
                    None => dirty_pages.is_empty(),
                })
                && let Some(query) = guard.queries.remove(pos)
            {
                return Some(PoolTask::Query(query));
            }

            if let Some(render) = Self::pick_best_render(
                &mut guard.renders,
                center_page,
                u8::MAX,
                Some(&dirty_pages),
                Some(doc_gen),
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PoolTask::Render(render));
            }

            if let Some(render) = Self::pop_next_center_out_locked(
                &mut guard,
                cache,
                false,
                &dirty_pages,
                doc_gen,
                latest_gen,
                None,
            ) {
                guard.in_flight.entry(render.key).or_default();
                return Some(PoolTask::Render(render));
            }

            if guard.closed {
                return None;
            }
            guard = self.cv.wait(guard).ok()?;
        }
    }
}

struct EngineShutdownGuard {
    queue: Arc<WorkQueue>,
}

impl Drop for EngineShutdownGuard {
    fn drop(&mut self) {
        self.queue.close();
    }
}

/// Thread-safe handle coordinating a primary mutable Poppler worker plus a pool
/// of parallel read-only Poppler render/query workers sharing zero-copy PDF bytes.
#[derive(Clone)]
pub struct PdfEngine {
    queue: Arc<WorkQueue>,
    cache: Arc<Mutex<BoundedRenderCache>>,
    text_cache: Arc<Mutex<LruCache<(u64, usize), PageTextLayout>>>,
    links_cache: Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    snapshot: Arc<Mutex<PdfSnapshot>>,
    doc_generation: Arc<AtomicU64>,
    render_generation: Arc<AtomicU64>,
    self_write_guard: Arc<Mutex<Option<Instant>>>,
    unsaved_flag: Arc<AtomicBool>,
    _shutdown: Arc<EngineShutdownGuard>,
}

impl PdfEngine {
    pub fn open(path: &Path, cache_capacity: usize) -> Result<Self> {
        Self::open_with_budget(path, cache_capacity, 48 * 1024 * 1024)
    }

    pub fn open_with_budget(
        path: &Path,
        cache_capacity: usize,
        cache_max_bytes: usize,
    ) -> Result<Self> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let cache = Arc::new(Mutex::new(BoundedRenderCache::new(
            cache_capacity,
            cache_max_bytes,
        )));
        let text_cap = NonZeroUsize::new(24).expect("non-zero text cache capacity");
        let text_cache = Arc::new(Mutex::new(LruCache::new(text_cap)));
        let links_cache = Arc::new(Mutex::new(HashMap::new()));
        let doc_generation = Arc::new(AtomicU64::new(1));
        let render_generation = Arc::new(AtomicU64::new(1));
        let self_write_guard = Arc::new(Mutex::new(None));
        let unsaved_flag = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(WorkQueue::new());

        let (shared_bytes, content_hash) = read_and_validate_pdf_bytes(&canonical)?;
        let snapshot = Arc::new(Mutex::new(PdfSnapshot {
            doc_generation: 1,
            snapshot_version: 1,
            bytes: Arc::clone(&shared_bytes),
            page_sizes: Vec::new(),
            dirty_pages: HashSet::new(),
        }));

        // Primary mutable worker opens and owns the mutable Poppler document on its thread.
        let (init_tx, init_rx) = mpsc::channel::<Result<Vec<PageSize>>>();
        let primary_queue = Arc::clone(&queue);
        let primary_bytes = Arc::clone(&shared_bytes);
        let primary_canonical = canonical.clone();
        let primary_cache = Arc::clone(&cache);
        let primary_text_cache = Arc::clone(&text_cache);
        let primary_links_cache = Arc::clone(&links_cache);
        let primary_snapshot = Arc::clone(&snapshot);
        let primary_doc_gen = Arc::clone(&doc_generation);
        let primary_render_gen = Arc::clone(&render_generation);
        let primary_self_write = Arc::clone(&self_write_guard);
        let primary_unsaved = Arc::clone(&unsaved_flag);

        thread::Builder::new()
            .name("mobi-pdf-primary".into())
            .spawn(move || {
                let doc = match open_doc_from_shared(&primary_canonical, primary_bytes) {
                    Ok(doc) => {
                        let sizes = collect_page_sizes(&doc);
                        let _ = init_tx.send(Ok(sizes));
                        doc
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                run_primary_worker(
                    primary_queue,
                    primary_canonical,
                    doc,
                    content_hash,
                    primary_cache,
                    primary_text_cache,
                    primary_links_cache,
                    primary_snapshot,
                    primary_doc_gen,
                    primary_render_gen,
                    primary_self_write,
                    primary_unsaved,
                );
            })
            .map_err(|e| MobiError::Internal(format!("failed to spawn primary PDF worker: {e}")))?;

        let initial_sizes = init_rx
            .recv()
            .map_err(|_| MobiError::Internal("PDF worker exited during init".into()))??;
        if let Ok(mut guard) = snapshot.lock() {
            guard.page_sizes = initial_sizes;
        }

        // Parallel read-only render/query worker pool (total 2..=4 workers).
        let total_workers = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(2, 4);
        let extra_workers = total_workers.saturating_sub(1);
        for idx in 0..extra_workers {
            let p_queue = Arc::clone(&queue);
            let p_cache = Arc::clone(&cache);
            let p_snapshot = Arc::clone(&snapshot);
            let p_doc_gen = Arc::clone(&doc_generation);
            let p_render_gen = Arc::clone(&render_generation);
            thread::Builder::new()
                .name(format!("mobi-pdf-pool-{idx}"))
                .spawn(move || {
                    run_pool_worker(
                        p_queue,
                        p_cache,
                        p_snapshot,
                        p_doc_gen,
                        p_render_gen,
                    );
                })
                .map_err(|e| {
                    MobiError::Internal(format!("failed to spawn pool PDF worker: {e}"))
                })?;
        }

        let shutdown = Arc::new(EngineShutdownGuard {
            queue: Arc::clone(&queue),
        });

        Ok(Self {
            queue,
            cache,
            text_cache,
            links_cache,
            snapshot,
            doc_generation,
            render_generation,
            self_write_guard,
            unsaved_flag,
            _shutdown: shutdown,
        })
    }

    pub fn metadata(&self) -> Result<DocumentMetadata> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::GetMetadata { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn outline(&self) -> Result<DocumentOutline> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::GetOutline { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    /// Fast outline check for startup: returns native PDF outline immediately if present;
    /// otherwise returns `(empty AutoDetected, true)` so caller can compute headings asynchronously.
    pub fn native_outline_or_defer(&self) -> Result<(DocumentOutline, bool)> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::GetNativeOutlineFast { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    /// Queue background automatic heading detection at low priority (after visible page renders).
    pub fn detect_auto_outline_async<F>(&self, on_done: F) -> Result<()>
    where
        F: FnOnce(DocumentOutline) + Send + 'static,
    {
        self.queue.push_query(QueryCommand::DetectAutoOutline {
            reply: Box::new(on_done),
        })
    }

    pub fn doc_generation(&self) -> u64 {
        self.doc_generation.load(Ordering::SeqCst)
    }

    /// Bump render generation when zoom changes so queued stale renders skip work.
    pub fn bump_render_generation(&self) -> u64 {
        let next = self.render_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.queue.prune_stale(next);
        next
    }

    /// Synchronize client-assigned render generation atomically without a prior roundtrip.
    pub fn sync_render_generation(&self, client_gen: u64) -> u64 {
        if client_gen == 0 {
            return self.render_generation.load(Ordering::SeqCst);
        }
        let prev = self.render_generation.fetch_max(client_gen, Ordering::SeqCst);
        let current = prev.max(client_gen);
        if current > prev {
            self.queue.prune_stale(current);
        }
        current
    }

    pub fn current_render_generation(&self) -> u64 {
        self.render_generation.load(Ordering::SeqCst)
    }

    pub fn render_page(
        &self,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        request_gen: u64,
    ) -> Result<RenderedPage> {
        self.render_page_with_priority(page_index, scale, pt_w, pt_h, request_gen, 0)
    }

    /// Fast cache check before touching worker pool, then prioritized parallel background render.
    pub fn render_page_with_priority(
        &self,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        request_gen: u64,
        priority: u8,
    ) -> Result<RenderedPage> {
        let latest = self.sync_render_generation(request_gen);
        if request_gen != 0 && request_gen < latest {
            return Err(MobiError::Pdf("stale render cancelled".into()));
        }

        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        let key = make_cache_key(doc_gen, page_index, pt_w, pt_h, scale);

        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get(&key)
        {
            return Ok((*cached).clone());
        }

        let (reply, rx) = mpsc::channel();
        self.queue.push_render(
            page_index,
            scale,
            pt_w,
            pt_h,
            request_gen,
            doc_gen,
            priority,
            latest,
            RenderReply::Rgba(reply),
        )?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    /// Update the center-out progressive rendering focus for the live BMP viewer.
    pub fn set_render_focus(&self, center_page: usize, scale: f64, request_gen: u64) {
        self.set_render_focus_with_format(center_page, scale, request_gen, RenderFormat::Bmp);
    }

    /// Update the center-out progressive rendering focus with an explicit output format.
    pub fn set_render_focus_with_format(
        &self,
        center_page: usize,
        scale: f64,
        request_gen: u64,
        format: RenderFormat,
    ) {
        let latest = self.sync_render_generation(request_gen);
        if request_gen != 0 && request_gen < latest {
            return;
        }
        let Some((doc_gen, page_sizes)) = self
            .snapshot
            .lock()
            .ok()
            .map(|s| (s.doc_generation, s.page_sizes.clone()))
        else {
            return;
        };
        let cache_max_bytes = self.cache.lock().map(|c| c.max_bytes()).unwrap_or(48 * 1024 * 1024);
        self.queue.set_render_focus(RenderFocusRequest {
            center_page,
            scale,
            request_gen,
            doc_generation: doc_gen,
            page_sizes,
            cache_max_bytes,
            format,
        });
    }

    /// Check whether a page at the given dimensions/scale and format is currently cached.
    pub fn is_page_cached(
        &self,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        format: RenderFormat,
    ) -> bool {
        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        let key = make_cache_key(doc_gen, page_index, pt_w, pt_h, scale);
        self.cache
            .lock()
            .map(|c| c.contains(&key, format))
            .unwrap_or(false)
    }

    /// Non-blocking BMP render for `mobipage://` protocol: checks cache synchronously,
    /// otherwise dispatches across the parallel Poppler worker pool and invokes `on_done`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_page_bmp_async<F>(
        &self,
        expected_doc_gen: u64,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        request_gen: u64,
        priority: u8,
        on_done: F,
    ) where
        F: FnOnce(Result<RenderedBmp>) + Send + 'static,
    {
        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        if expected_doc_gen != 0 && expected_doc_gen != doc_gen {
            on_done(Err(MobiError::Pdf("stale document generation".into())));
            return;
        }

        let latest = self.sync_render_generation(request_gen);
        if request_gen != 0 && request_gen < latest {
            on_done(Err(MobiError::Pdf("stale render cancelled".into())));
            return;
        }

        let key = make_cache_key(doc_gen, page_index, pt_w, pt_h, scale);
        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get_bmp(&key)
        {
            on_done(Ok((*cached).clone()));
            return;
        }

        if let Err(err) = self.queue.push_render(
            page_index,
            scale,
            pt_w,
            pt_h,
            request_gen,
            doc_gen,
            priority,
            latest,
            RenderReply::Bmp(Box::new(on_done)),
        ) {
            log::warn!("failed to enqueue async BMP render: {err}");
        }
    }

    /// Non-blocking packed-RGBA render for direct `fetch("mobipage://...")`: checks cache
    /// synchronously, otherwise dispatches across the parallel Poppler worker pool.
    #[allow(clippy::too_many_arguments)]
    pub fn render_page_rgba_async<F>(
        &self,
        expected_doc_gen: u64,
        page_index: usize,
        scale: f64,
        pt_w: f64,
        pt_h: f64,
        request_gen: u64,
        priority: u8,
        on_done: F,
    ) where
        F: FnOnce(Result<RenderedPage>) + Send + 'static,
    {
        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        if expected_doc_gen != 0 && expected_doc_gen != doc_gen {
            on_done(Err(MobiError::Pdf("stale document generation".into())));
            return;
        }

        let latest = self.sync_render_generation(request_gen);
        if request_gen != 0 && request_gen < latest {
            on_done(Err(MobiError::Pdf("stale render cancelled".into())));
            return;
        }

        let key = make_cache_key(doc_gen, page_index, pt_w, pt_h, scale);
        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get(&key)
        {
            on_done(Ok((*cached).clone()));
            return;
        }

        if let Err(err) = self.queue.push_render(
            page_index,
            scale,
            pt_w,
            pt_h,
            request_gen,
            doc_gen,
            priority,
            latest,
            RenderReply::RgbaCb(Box::new(on_done)),
        ) {
            log::warn!("failed to enqueue async RGBA render: {err}");
        }
    }

    pub fn page_text_layout(&self, page_index: usize) -> Result<PageTextLayout> {
        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        if let Ok(mut guard) = self.text_cache.lock()
            && let Some(cached) = guard.get(&(doc_gen, page_index))
        {
            return Ok(cached.clone());
        }

        let (reply, rx) = mpsc::channel();
        self.queue
            .push_query(QueryCommand::GetPageTextLayout { page_index, reply })?;
        let layout = rx
            .recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))??;

        if self.doc_generation.load(Ordering::SeqCst) == doc_gen
            && let Ok(mut guard) = self.text_cache.lock()
        {
            guard.put((doc_gen, page_index), layout.clone());
        }
        Ok(layout)
    }

    pub fn page_links(&self, page_index: usize) -> Result<PageLinksDto> {
        let doc_gen = self.doc_generation.load(Ordering::SeqCst);
        if let Ok(guard) = self.links_cache.lock()
            && let Some(cached) = guard.get(&(doc_gen, page_index))
        {
            return Ok(cached.clone());
        }

        let (reply, rx) = mpsc::channel();
        self.queue
            .push_query(QueryCommand::GetPageLinks { page_index, reply })?;
        let dto = rx
            .recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))??;

        if self.doc_generation.load(Ordering::SeqCst) == doc_gen
            && let Ok(mut guard) = self.links_cache.lock()
        {
            guard.insert((doc_gen, page_index), dto.clone());
        }
        Ok(dto)
    }

    pub fn add_highlight(
        &self,
        page_index: usize,
        rects: Vec<TopDownRect>,
        selected_text: String,
        color: HighlightColor,
    ) -> Result<bool> {
        let (reply, rx) = mpsc::channel();
        self.queue.push_control(ControlCommand::AddHighlight {
            page_index,
            rects,
            selected_text,
            color,
            reply,
        })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn list_highlights(&self) -> Result<Vec<HighlightDto>> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::ListHighlights { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn remove_highlight(&self, page_index: usize, highlight_index: usize) -> Result<bool> {
        let (reply, rx) = mpsc::channel();
        self.queue.push_control(ControlCommand::RemoveHighlight {
            page_index,
            highlight_index,
            reply,
        })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn save_document(&self) -> Result<DocumentMetadata> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::SaveDocument { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn discard_unsaved(&self) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::DiscardUnsaved { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn reload_from_disk(&self) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::ReloadFromDisk { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn switch_document(&self, new_path: PathBuf) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(ControlCommand::SwitchDocument { new_path, reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.unsaved_flag.load(Ordering::SeqCst)
    }

    pub fn has_unsaved_changes_sync(&self) -> bool {
        let (reply, rx) = mpsc::channel();
        if self
            .queue
            .push_control(ControlCommand::HasUnsavedChanges { reply })
            .is_err()
        {
            return self.has_unsaved_changes();
        }
        rx.recv().unwrap_or_else(|_| self.has_unsaved_changes())
    }

    pub fn cache_bytes(&self) -> usize {
        self.cache.lock().map(|c| c.total_bytes()).unwrap_or(0)
    }

    /// Returns true if a recent self-initiated save just occurred (within 1.5s).
    pub fn is_recent_self_write(&self) -> bool {
        if let Ok(guard) = self.self_write_guard.lock()
            && let Some(ts) = *guard
        {
            return ts.elapsed() < Duration::from_millis(1500);
        }
        false
    }
}

fn make_cache_key(
    doc_generation: u64,
    page_index: usize,
    pt_w: f64,
    pt_h: f64,
    scale: f64,
) -> RenderCacheKey {
    let width_px = ((pt_w * scale).round() as i32).clamp(1, 8192) as u32;
    let height_px = ((pt_h * scale).round() as i32).clamp(1, 8192) as u32;
    RenderCacheKey {
        doc_generation,
        page_index,
        width_px,
        height_px,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_primary_worker(
    queue: Arc<WorkQueue>,
    mut path: PathBuf,
    mut doc: poppler::Document,
    mut content_hash: String,
    cache: Arc<Mutex<BoundedRenderCache>>,
    text_cache: Arc<Mutex<LruCache<(u64, usize), PageTextLayout>>>,
    links_cache: Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    snapshot: Arc<Mutex<PdfSnapshot>>,
    doc_generation: Arc<AtomicU64>,
    render_generation: Arc<AtomicU64>,
    self_write_guard: Arc<Mutex<Option<Instant>>>,
    unsaved_flag: Arc<AtomicBool>,
) {
    let mut has_unsaved = false;

    while let Some(task) = queue.pop_next_primary(&render_generation, &snapshot, &cache) {
        match task {
            PrimaryTask::Control(cmd) => match cmd {
                ControlCommand::GetMetadata { reply } => {
                    let doc_gen = doc_generation.load(Ordering::SeqCst);
                    let _ = reply.send(Ok(build_metadata(
                        &path,
                        &doc,
                        &content_hash,
                        doc_gen,
                        has_unsaved,
                    )));
                }
                ControlCommand::GetOutline { reply } => {
                    let outline = extract_outline(&doc);
                    trim_os_heap();
                    let _ = reply.send(Ok(outline));
                }
                ControlCommand::GetNativeOutlineFast { reply } => {
                    let res = match extract_native_outline_only(&doc) {
                        Some(native) => (native, false),
                        None => (
                            DocumentOutline {
                                source: OutlineSource::AutoDetected,
                                items: Vec::new(),
                            },
                            doc.n_pages() > 0,
                        ),
                    };
                    let _ = reply.send(Ok(res));
                }
                ControlCommand::AddHighlight {
                    page_index,
                    rects,
                    selected_text,
                    color,
                    reply,
                } => {
                    let res = match doc.page(page_index as i32) {
                        Some(page) => {
                            add_highlight_to_page(&doc, &page, &rects, &selected_text, color).map(
                                |()| {
                                    has_unsaved = true;
                                    unsaved_flag.store(true, Ordering::SeqCst);
                                    if let Ok(mut guard) = cache.lock() {
                                        guard.invalidate_page(page_index);
                                    }
                                    if let Ok(mut guard) = snapshot.lock() {
                                        guard.dirty_pages.insert(page_index);
                                    }
                                    true
                                },
                            )
                        }
                        None => Err(MobiError::PageOutOfRange(page_index)),
                    };
                    let _ = reply.send(res);
                }
                ControlCommand::ListHighlights { reply } => {
                    let _ = reply.send(Ok(list_document_highlights(&doc)));
                }
                ControlCommand::RemoveHighlight {
                    page_index,
                    highlight_index,
                    reply,
                } => {
                    let res = match doc.page(page_index as i32) {
                        Some(page) => remove_highlight_from_page(&page, highlight_index).inspect(
                            |&removed| {
                                if removed {
                                    has_unsaved = true;
                                    unsaved_flag.store(true, Ordering::SeqCst);
                                    if let Ok(mut guard) = cache.lock() {
                                        guard.invalidate_page(page_index);
                                    }
                                    if let Ok(mut guard) = snapshot.lock() {
                                        guard.dirty_pages.insert(page_index);
                                    }
                                }
                            },
                        ),
                        None => Err(MobiError::PageOutOfRange(page_index)),
                    };
                    let _ = reply.send(res);
                }
                ControlCommand::SaveDocument { reply } => {
                    let res = save_poppler_document(&doc, &path, &self_write_guard).map(
                        |(hash, new_bytes)| {
                            content_hash = hash;
                            has_unsaved = false;
                            unsaved_flag.store(false, Ordering::SeqCst);
                            if let Ok(mut guard) = snapshot.lock() {
                                guard.bytes = new_bytes;
                                guard.snapshot_version += 1;
                                guard.dirty_pages.clear();
                            }
                            let doc_gen = doc_generation.load(Ordering::SeqCst);
                            build_metadata(&path, &doc, &content_hash, doc_gen, false)
                        },
                    );
                    let _ = reply.send(res);
                }
                ControlCommand::DiscardUnsaved { reply } => {
                    let res = reload_doc_inner(
                        &path,
                        &mut doc,
                        &mut content_hash,
                        &cache,
                        &text_cache,
                        &links_cache,
                        &snapshot,
                        &queue,
                        &doc_generation,
                        &mut has_unsaved,
                        &unsaved_flag,
                    );
                    let _ = reply.send(res);
                }
                ControlCommand::ReloadFromDisk { reply } => {
                    let res = reload_doc_inner(
                        &path,
                        &mut doc,
                        &mut content_hash,
                        &cache,
                        &text_cache,
                        &links_cache,
                        &snapshot,
                        &queue,
                        &doc_generation,
                        &mut has_unsaved,
                        &unsaved_flag,
                    );
                    let _ = reply.send(res);
                }
                ControlCommand::SwitchDocument { new_path, reply } => {
                    let res = switch_doc_inner(
                        &mut path,
                        new_path,
                        &mut doc,
                        &mut content_hash,
                        &cache,
                        &text_cache,
                        &links_cache,
                        &snapshot,
                        &queue,
                        &doc_generation,
                        &mut has_unsaved,
                        &unsaved_flag,
                    );
                    let _ = reply.send(res);
                }
                ControlCommand::HasUnsavedChanges { reply } => {
                    let _ = reply.send(has_unsaved);
                }
            },
            PrimaryTask::Render(render) => {
                execute_render_task(
                    &doc,
                    render,
                    doc_generation.load(Ordering::SeqCst),
                    &render_generation,
                    &cache,
                    &queue,
                );
            }
            PrimaryTask::Query(query) => {
                execute_query_task(&doc, query);
            }
        }
    }
}

fn run_pool_worker(
    queue: Arc<WorkQueue>,
    cache: Arc<Mutex<BoundedRenderCache>>,
    snapshot: Arc<Mutex<PdfSnapshot>>,
    doc_generation: Arc<AtomicU64>,
    render_generation: Arc<AtomicU64>,
) {
    let mut local_doc: Option<(u64, poppler::Document)> = None;

    while let Some(task) = queue.pop_next_pool(&render_generation, &snapshot, &cache) {
        let current_doc_gen = doc_generation.load(Ordering::SeqCst);
        let snap_info = snapshot
            .lock()
            .ok()
            .map(|s| (s.snapshot_version, Arc::clone(&s.bytes)));
        let Some((snap_ver, bytes)) = snap_info else {
            continue;
        };

        let needs_reopen = match &local_doc {
            Some((v, _)) => *v != snap_ver,
            None => true,
        };
        if needs_reopen {
            let gbytes = glib::Bytes::from_owned(SharedPdfBytes(bytes));
            match poppler::Document::from_bytes(&gbytes, None) {
                Ok(d) => local_doc = Some((snap_ver, d)),
                Err(e) => {
                    log::error!("pool worker failed to open Poppler doc: {e}");
                    if let PoolTask::Render(r) = task {
                        let extra = queue.take_in_flight_waiters(&r.key);
                        for w in r.waiters.into_iter().chain(extra) {
                            w.send_stale();
                        }
                    }
                    continue;
                }
            }
        }

        let Some((_, doc)) = &local_doc else {
            continue;
        };

        match task {
            PoolTask::Render(render) => {
                execute_render_task(
                    doc,
                    render,
                    current_doc_gen,
                    &render_generation,
                    &cache,
                    &queue,
                );
            }
            PoolTask::Query(query) => {
                execute_query_task(doc, query);
            }
        }
    }
}

fn execute_query_task(doc: &poppler::Document, query: QueryCommand) {
    match query {
        QueryCommand::GetPageTextLayout { page_index, reply } => {
            let res = match doc.page(page_index as i32) {
                Some(page) => Ok(extract_page_text_layout(&page, page_index)),
                None => Err(MobiError::PageOutOfRange(page_index)),
            };
            let _ = reply.send(res);
        }
        QueryCommand::GetPageLinks { page_index, reply } => {
            let res = match doc.page(page_index as i32) {
                Some(page) => Ok(extract_page_links(doc, &page, page_index)),
                None => Err(MobiError::PageOutOfRange(page_index)),
            };
            let _ = reply.send(res);
        }
        QueryCommand::DetectAutoOutline { reply } => {
            let outline = detect_headings_outline(doc);
            trim_os_heap();
            reply(outline);
        }
    }
}

struct InFlightCleanupGuard<'a> {
    queue: &'a WorkQueue,
    key: InFlightKey,
    completed: bool,
}

impl Drop for InFlightCleanupGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let extra = self.queue.take_in_flight_waiters(&self.key);
            for w in extra {
                w.send_stale();
            }
        }
    }
}

fn deliver_rgba_waiters(waiters: Vec<RenderReply>, res: &Result<RenderedPage>) {
    for w in waiters {
        match w {
            RenderReply::Rgba(tx) => {
                let _ = tx.send(clone_render_result(res));
            }
            RenderReply::RgbaCb(cb) => cb(clone_render_result(res)),
            RenderReply::Bmp(_) => {}
        }
    }
}

fn deliver_bmp_waiters(waiters: Vec<RenderReply>, res: &Result<RenderedBmp>) {
    for w in waiters {
        if let RenderReply::Bmp(cb) = w {
            cb(clone_bmp_result(res));
        }
    }
}

fn clone_render_result(res: &Result<RenderedPage>) -> Result<RenderedPage> {
    match res {
        Ok(p) => Ok(p.clone()),
        Err(e) => Err(MobiError::Pdf(e.to_string())),
    }
}

fn clone_bmp_result(res: &Result<RenderedBmp>) -> Result<RenderedBmp> {
    match res {
        Ok(b) => Ok(b.clone()),
        Err(e) => Err(MobiError::Pdf(e.to_string())),
    }
}

fn execute_render_task(
    doc: &poppler::Document,
    render: QueuedRender,
    current_doc_gen: u64,
    render_generation: &AtomicU64,
    cache: &Arc<Mutex<BoundedRenderCache>>,
    queue: &WorkQueue,
) {
    let mut guard = InFlightCleanupGuard {
        queue,
        key: render.key,
        completed: false,
    };

    let finish_stale = |guard: &mut InFlightCleanupGuard<'_>, waiters: Vec<RenderReply>| {
        let extra = guard.queue.take_in_flight_waiters(&guard.key);
        guard.completed = true;
        for w in waiters.into_iter().chain(extra) {
            w.send_stale();
        }
    };

    if render.doc_generation != 0 && render.doc_generation != current_doc_gen {
        finish_stale(&mut guard, render.waiters);
        return;
    }
    if render.request_gen != 0 && render.request_gen < render_generation.load(Ordering::SeqCst) {
        finish_stale(&mut guard, render.waiters);
        return;
    }

    let is_bmp = render.key.4 == RenderFormat::Bmp.tag();
    let Some(page) = doc.page(render.page_index as i32) else {
        let extra = guard.queue.take_in_flight_waiters(&guard.key);
        guard.completed = true;
        let err_msg = format!("page index {} out of range", render.page_index);
        for w in render.waiters.into_iter().chain(extra) {
            match w {
                RenderReply::Rgba(tx) => {
                    let _ = tx.send(Err(MobiError::PageOutOfRange(render.page_index)));
                }
                RenderReply::RgbaCb(cb) => cb(Err(MobiError::PageOutOfRange(render.page_index))),
                RenderReply::Bmp(cb) => cb(Err(MobiError::Pdf(err_msg.clone()))),
            }
        }
        return;
    };

    let (pt_w, pt_h) = page.size();
    let key = make_cache_key(
        current_doc_gen,
        render.page_index,
        pt_w,
        pt_h,
        render.scale,
    );

    if is_bmp {
        if let Ok(mut c) = cache.lock()
            && let Some(hit) = c.get_bmp(&key)
        {
            let extra = guard.queue.take_in_flight_waiters(&guard.key);
            guard.completed = true;
            let all: Vec<_> = render.waiters.into_iter().chain(extra).collect();
            deliver_bmp_waiters(all, &Ok((*hit).clone()));
            return;
        }
        let rendered = render_page_bmp(&page, render.scale);
        let extra = guard.queue.take_in_flight_waiters(&guard.key);
        guard.completed = true;
        let all_waiters: Vec<_> = render.waiters.into_iter().chain(extra).collect();

        let obsolete_bg = all_waiters.is_empty()
            && ((render.request_gen != 0
                && render.request_gen < render_generation.load(Ordering::SeqCst))
                || (render.focus_gen != 0 && render.focus_gen < queue.current_focus_gen()));
        if obsolete_bg {
            return;
        }
        if render.request_gen != 0 && render.request_gen < render_generation.load(Ordering::SeqCst)
        {
            for w in all_waiters {
                w.send_stale();
            }
            return;
        }
        if let Ok(ref bmp) = rendered
            && let Ok(mut c) = cache.lock()
        {
            c.put_bmp(key, Arc::new(bmp.clone()));
        }
        deliver_bmp_waiters(all_waiters, &rendered);
    } else {
        if let Ok(mut c) = cache.lock()
            && let Some(hit) = c.get(&key)
        {
            let extra = guard.queue.take_in_flight_waiters(&guard.key);
            guard.completed = true;
            let all: Vec<_> = render.waiters.into_iter().chain(extra).collect();
            deliver_rgba_waiters(all, &Ok((*hit).clone()));
            return;
        }
        let rendered = render_page_rgba(&page, render.scale);
        let extra = guard.queue.take_in_flight_waiters(&guard.key);
        guard.completed = true;
        let all_waiters: Vec<_> = render.waiters.into_iter().chain(extra).collect();

        let obsolete_bg = all_waiters.is_empty()
            && ((render.request_gen != 0
                && render.request_gen < render_generation.load(Ordering::SeqCst))
                || (render.focus_gen != 0 && render.focus_gen < queue.current_focus_gen()));
        if obsolete_bg {
            return;
        }
        if render.request_gen != 0 && render.request_gen < render_generation.load(Ordering::SeqCst)
        {
            for w in all_waiters {
                w.send_stale();
            }
            return;
        }
        if let Ok(ref page_rgba) = rendered
            && let Ok(mut c) = cache.lock()
        {
            c.put(key, Arc::new(page_rgba.clone()));
        }
        deliver_rgba_waiters(all_waiters, &rendered);
    }
}

#[allow(clippy::too_many_arguments)]
fn switch_doc_inner(
    path: &mut PathBuf,
    new_path: PathBuf,
    doc: &mut poppler::Document,
    content_hash: &mut String,
    cache: &Arc<Mutex<BoundedRenderCache>>,
    text_cache: &Arc<Mutex<LruCache<(u64, usize), PageTextLayout>>>,
    links_cache: &Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    snapshot: &Arc<Mutex<PdfSnapshot>>,
    queue: &Arc<WorkQueue>,
    doc_generation: &Arc<AtomicU64>,
    has_unsaved: &mut bool,
    unsaved_flag: &Arc<AtomicBool>,
) -> Result<ReloadOutcome> {
    let canonical = std::fs::canonicalize(&new_path).unwrap_or(new_path);
    let outcome = reload_doc_inner(
        &canonical,
        doc,
        content_hash,
        cache,
        text_cache,
        links_cache,
        snapshot,
        queue,
        doc_generation,
        has_unsaved,
        unsaved_flag,
    )?;
    *path = canonical;
    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
fn reload_doc_inner(
    path: &Path,
    doc: &mut poppler::Document,
    content_hash: &mut String,
    cache: &Arc<Mutex<BoundedRenderCache>>,
    text_cache: &Arc<Mutex<LruCache<(u64, usize), PageTextLayout>>>,
    links_cache: &Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    snapshot: &Arc<Mutex<PdfSnapshot>>,
    queue: &Arc<WorkQueue>,
    doc_generation: &Arc<AtomicU64>,
    has_unsaved: &mut bool,
    unsaved_flag: &Arc<AtomicBool>,
) -> Result<ReloadOutcome> {
    let (new_doc, new_hash, new_bytes) = open_poppler_document_with_bytes(path)?;
    *doc = new_doc;
    *content_hash = new_hash;
    *has_unsaved = false;
    unsaved_flag.store(false, Ordering::SeqCst);
    let new_gen = doc_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let new_sizes = collect_page_sizes(doc);
    queue.clear_center_out();
    if let Ok(mut guard) = snapshot.lock() {
        guard.doc_generation = new_gen;
        guard.snapshot_version += 1;
        guard.bytes = new_bytes;
        guard.page_sizes = new_sizes;
        guard.dirty_pages.clear();
    }
    if let Ok(mut guard) = cache.lock() {
        guard.clear();
    }
    if let Ok(mut guard) = text_cache.lock() {
        guard.clear();
    }
    if let Ok(mut guard) = links_cache.lock() {
        guard.clear();
    }
    let metadata = build_metadata(path, doc, content_hash, new_gen, false);
    let outline = extract_outline(doc);
    trim_os_heap();
    Ok(ReloadOutcome { metadata, outline })
}

/// Ask glibc to return freed large/medium arena pages back to the kernel.
fn trim_os_heap() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}

fn save_poppler_document(
    doc: &poppler::Document,
    target_path: &Path,
    self_write_guard: &Arc<Mutex<Option<Instant>>>,
) -> Result<(String, Arc<Vec<u8>>)> {
    let parent = target_path
        .parent()
        .ok_or_else(|| MobiError::Pdf("target PDF has no parent directory".into()))?;
    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.pdf");
    let tmp_path = parent.join(format!(".{file_name}.mobi.tmp"));
    let tmp_uri = url::Url::from_file_path(&tmp_path)
        .map_err(|()| MobiError::Pdf(format!("invalid path URI: {}", tmp_path.display())))?;

    if let Ok(mut guard) = self_write_guard.lock() {
        *guard = Some(Instant::now());
    }

    doc.save(tmp_uri.as_str()).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        MobiError::Pdf(format!("failed to save PDF: {e}"))
    })?;

    std::fs::rename(&tmp_path, target_path).map_err(|source| {
        let _ = std::fs::remove_file(&tmp_path);
        MobiError::Io {
            path: target_path.to_path_buf(),
            source,
        }
    })?;

    if let Ok(mut guard) = self_write_guard.lock() {
        *guard = Some(Instant::now());
    }

    let bytes = std::fs::read(target_path).map_err(|source| MobiError::Io {
        path: target_path.to_path_buf(),
        source,
    })?;
    let hash = compute_file_sha256_bytes(&bytes);
    Ok((hash, Arc::new(bytes)))
}

/// Verify the file looks complete (`%PDF-` header and `%%EOF` marker in trailer)
/// and open it with Poppler.
pub fn open_poppler_document(path: &Path) -> Result<(poppler::Document, String)> {
    let (doc, hash, _) = open_poppler_document_with_bytes(path)?;
    Ok((doc, hash))
}

pub fn open_poppler_document_with_bytes(
    path: &Path,
) -> Result<(poppler::Document, String, Arc<Vec<u8>>)> {
    let (shared, hash) = read_and_validate_pdf_bytes(path)?;
    let doc = open_doc_from_shared(path, Arc::clone(&shared))?;
    Ok((doc, hash, shared))
}

fn read_and_validate_pdf_bytes(path: &Path) -> Result<(Arc<Vec<u8>>, String)> {
    let bytes = std::fs::read(path).map_err(|source| MobiError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    if bytes.len() < 16 || !bytes.starts_with(b"%PDF-") {
        return Err(MobiError::PdfOpen {
            path: path.to_path_buf(),
            message: "incomplete or invalid PDF header".into(),
        });
    }

    let tail_start = bytes.len().saturating_sub(4096);
    if !bytes[tail_start..].windows(5).any(|w| w == b"%%EOF") {
        return Err(MobiError::PdfOpen {
            path: path.to_path_buf(),
            message: "PDF appears incomplete (missing %%EOF marker)".into(),
        });
    }

    let hash = compute_file_sha256_bytes(&bytes);
    Ok((Arc::new(bytes), hash))
}

fn open_doc_from_shared(path: &Path, shared: Arc<Vec<u8>>) -> Result<poppler::Document> {
    let gbytes = glib::Bytes::from_owned(SharedPdfBytes(shared));
    let doc = poppler::Document::from_bytes(&gbytes, None).map_err(|e| MobiError::PdfOpen {
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;

    if doc.n_pages() <= 0 {
        return Err(MobiError::PdfOpen {
            path: path.to_path_buf(),
            message: "PDF has zero pages".into(),
        });
    }

    Ok(doc)
}

/// Fast pre-check that avoids reading entire large files if a writer hasn't finished `%%EOF` yet.
pub fn is_pdf_file_ready(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if meta.len() < 16 {
        return false;
    }
    let mut header = [0u8; 5];
    if file.read_exact(&mut header).is_err() || &header != b"%PDF-" {
        return false;
    }
    let tail_len = meta.len().min(4096) as usize;
    if file.seek(SeekFrom::End(-(tail_len as i64))).is_err() {
        return false;
    }
    let mut tail = vec![0u8; tail_len];
    if file.read_exact(&mut tail).is_err() {
        return false;
    }
    tail.windows(5).any(|w| w == b"%%EOF")
}

fn compute_file_sha256_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn collect_page_sizes(doc: &poppler::Document) -> Vec<PageSize> {
    let page_count = doc.n_pages().max(0) as usize;
    let mut page_sizes = Vec::with_capacity(page_count);
    for idx in 0..page_count {
        let (width, height) = doc
            .page(idx as i32)
            .map(|p| p.size())
            .unwrap_or((612.0, 792.0));
        page_sizes.push(PageSize { width, height });
    }
    page_sizes
}

fn build_metadata(
    path: &Path,
    doc: &poppler::Document,
    content_hash: &str,
    generation: u64,
    has_unsaved_changes: bool,
) -> DocumentMetadata {
    let page_sizes = collect_page_sizes(doc);
    let page_count = page_sizes.len();

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("document.pdf")
        .to_string();

    DocumentMetadata {
        file_path: path.display().to_string(),
        file_name,
        title: doc
            .title()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty()),
        page_count,
        page_sizes,
        content_hash: content_hash.to_string(),
        generation,
        has_unsaved_changes,
    }
}

