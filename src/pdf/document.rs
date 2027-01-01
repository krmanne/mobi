use std::collections::{HashMap, VecDeque};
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

use crate::bookmarks::compute_file_sha256;
use crate::error::{MobiError, Result};
use crate::keybinds::HighlightColor;
use crate::links::{PageLinksDto, extract_page_links};
use crate::pdf::annotations::{
    HighlightDto, PageTextLayout, TopDownRect, add_highlight_to_page, extract_page_text_layout,
    list_document_highlights, remove_highlight_from_page,
};
use crate::pdf::outline::{DocumentOutline, extract_outline};
use crate::pdf::renderer::{RenderCacheKey, RenderedPage, render_page_rgba};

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

/// LRU render cache bounded by both entry count and total byte footprint.
pub struct BoundedRenderCache {
    lru: LruCache<RenderCacheKey, Arc<RenderedPage>>,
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
        self.lru.get(key).cloned()
    }

    pub fn put(&mut self, key: RenderCacheKey, value: Arc<RenderedPage>) {
        let entry_bytes = value.packed_rgba.len();
        if entry_bytes > self.max_bytes {
            return;
        }
        if let Some(prev) = self.lru.pop(&key) {
            let freed = prev.packed_rgba.len();
            self.total_bytes = self.total_bytes.saturating_sub(freed);
            self.evicted_since_trim += freed;
        }
        while self.total_bytes + entry_bytes > self.max_bytes {
            let Some((_, evicted)) = self.lru.pop_lru() else {
                break;
            };
            let freed = evicted.packed_rgba.len();
            self.total_bytes = self.total_bytes.saturating_sub(freed);
            self.evicted_since_trim += freed;
        }
        if let Some((_, displaced)) = self.lru.push(key, value) {
            let freed = displaced.packed_rgba.len();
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
        let keys: Vec<RenderCacheKey> = self
            .lru
            .iter()
            .filter_map(|(k, _)| {
                if k.page_index == page_index {
                    Some(*k)
                } else {
                    None
                }
            })
            .collect();
        for k in keys {
            if let Some(removed) = self.lru.pop(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.packed_rgba.len());
            }
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

enum PdfCommand {
    GetMetadata {
        reply: mpsc::Sender<Result<DocumentMetadata>>,
    },
    GetOutline {
        reply: mpsc::Sender<Result<DocumentOutline>>,
    },
    RenderPage {
        page_index: usize,
        scale: f64,
        request_gen: u64,
        reply: mpsc::Sender<Result<RenderedPage>>,
    },
    GetPageTextLayout {
        page_index: usize,
        reply: mpsc::Sender<Result<PageTextLayout>>,
    },
    GetPageLinks {
        page_index: usize,
        reply: mpsc::Sender<Result<PageLinksDto>>,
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

struct WorkQueueState {
    control: VecDeque<PdfCommand>,
    renders: Vec<QueuedRender>,
    closed: bool,
    seq: u64,
}

struct QueuedRender {
    seq: u64,
    priority: u8,
    request_gen: u64,
    page_index: usize,
    scale: f64,
    reply: mpsc::Sender<Result<RenderedPage>>,
}

struct WorkQueue {
    state: Mutex<WorkQueueState>,
    cv: Condvar,
}

impl WorkQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(WorkQueueState {
                control: VecDeque::new(),
                renders: Vec::new(),
                closed: false,
                seq: 0,
            }),
            cv: Condvar::new(),
        }
    }

    fn push_control(&self, cmd: PdfCommand) -> Result<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| MobiError::Internal("PDF queue lock poisoned".into()))?;
        if guard.closed {
            return Err(MobiError::Internal("PDF worker closed".into()));
        }
        guard.control.push_back(cmd);
        self.cv.notify_one();
        Ok(())
    }

    fn push_render(
        &self,
        page_index: usize,
        scale: f64,
        request_gen: u64,
        priority: u8,
        latest_gen: u64,
        reply: mpsc::Sender<Result<RenderedPage>>,
    ) -> Result<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| MobiError::Internal("PDF queue lock poisoned".into()))?;
        if guard.closed {
            return Err(MobiError::Internal("PDF worker closed".into()));
        }
        if request_gen != 0 && request_gen < latest_gen {
            let _ = reply.send(Err(MobiError::Pdf("stale render cancelled".into())));
            return Ok(());
        }

        // Prune obsolete queued renders for older zoom generations or duplicate page requests.
        Self::prune_stale_locked(&mut guard.renders, latest_gen);
        guard.renders.retain(|item| {
            if item.page_index == page_index && item.request_gen <= request_gen {
                let _ = item
                    .reply
                    .send(Err(MobiError::Pdf("stale render cancelled".into())));
                false
            } else {
                true
            }
        });

        let seq = guard.seq;
        guard.seq += 1;
        guard.renders.push(QueuedRender {
            seq,
            priority,
            request_gen,
            page_index,
            scale,
            reply,
        });
        self.cv.notify_one();
        Ok(())
    }

    fn prune_stale(&self, latest_gen: u64) {
        if let Ok(mut guard) = self.state.lock() {
            Self::prune_stale_locked(&mut guard.renders, latest_gen);
        }
    }

    fn prune_stale_locked(renders: &mut Vec<QueuedRender>, latest_gen: u64) {
        let mut i = 0;
        while i < renders.len() {
            if renders[i].request_gen != 0 && renders[i].request_gen < latest_gen {
                let stale = renders.swap_remove(i);
                let _ = stale
                    .reply
                    .send(Err(MobiError::Pdf("stale render cancelled".into())));
            } else {
                i += 1;
            }
        }
    }

    fn pop_next(&self, render_generation: &AtomicU64) -> Option<PdfCommand> {
        let mut guard = self.state.lock().ok()?;
        loop {
            if let Some(cmd) = guard.control.pop_front() {
                return Some(cmd);
            }

            let latest_gen = render_generation.load(Ordering::SeqCst);
            Self::prune_stale_locked(&mut guard.renders, latest_gen);

            if !guard.renders.is_empty() {
                // Pick lowest priority number, then highest request_gen, then earliest seq.
                let best_idx = guard
                    .renders
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        a.priority
                            .cmp(&b.priority)
                            .then_with(|| b.request_gen.cmp(&a.request_gen))
                            .then_with(|| a.seq.cmp(&b.seq))
                    })
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                let item = guard.renders.swap_remove(best_idx);
                return Some(PdfCommand::RenderPage {
                    page_index: item.page_index,
                    scale: item.scale,
                    request_gen: item.request_gen,
                    reply: item.reply,
                });
            }

            if guard.closed {
                return None;
            }
            guard = self.cv.wait(guard).ok()?;
        }
    }
}

/// Thread-safe handle communicating with a dedicated Poppler/Cairo worker thread.
#[derive(Clone)]
pub struct PdfEngine {
    queue: Arc<WorkQueue>,
    cache: Arc<Mutex<BoundedRenderCache>>,
    links_cache: Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    doc_generation: Arc<AtomicU64>,
    render_generation: Arc<AtomicU64>,
    self_write_guard: Arc<Mutex<Option<Instant>>>,
    unsaved_flag: Arc<AtomicBool>,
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
        let links_cache = Arc::new(Mutex::new(HashMap::new()));
        let doc_generation = Arc::new(AtomicU64::new(1));
        let render_generation = Arc::new(AtomicU64::new(1));
        let self_write_guard = Arc::new(Mutex::new(None));
        let unsaved_flag = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(WorkQueue::new());

        let (init_tx, init_rx) = mpsc::channel::<Result<()>>();
        let worker_queue = Arc::clone(&queue);
        let worker_cache = Arc::clone(&cache);
        let worker_links_cache = Arc::clone(&links_cache);
        let worker_doc_gen = Arc::clone(&doc_generation);
        let worker_render_gen = Arc::clone(&render_generation);
        let worker_self_write = Arc::clone(&self_write_guard);
        let worker_unsaved = Arc::clone(&unsaved_flag);

        thread::Builder::new()
            .name("mobi-pdf-worker".into())
            .spawn(move || {
                let (doc, content_hash) = match open_poppler_document(&canonical) {
                    Ok(loaded) => {
                        let _ = init_tx.send(Ok(()));
                        loaded
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                run_worker(
                    worker_queue,
                    canonical,
                    doc,
                    content_hash,
                    worker_cache,
                    worker_links_cache,
                    worker_doc_gen,
                    worker_render_gen,
                    worker_self_write,
                    worker_unsaved,
                );
            })
            .map_err(|e| MobiError::Internal(format!("failed to spawn PDF worker: {e}")))?;

        init_rx
            .recv()
            .map_err(|_| MobiError::Internal("PDF worker exited during init".into()))??;

        Ok(Self {
            queue,
            cache,
            links_cache,
            doc_generation,
            render_generation,
            self_write_guard,
            unsaved_flag,
        })
    }

    pub fn metadata(&self) -> Result<DocumentMetadata> {
        let (reply, rx) = mpsc::channel();
        self.queue.push_control(PdfCommand::GetMetadata { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn outline(&self) -> Result<DocumentOutline> {
        let (reply, rx) = mpsc::channel();
        self.queue.push_control(PdfCommand::GetOutline { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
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

    /// Fast cache check before touching worker queue, then prioritized background render.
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
        let width_px = ((pt_w * scale).round() as i32).clamp(1, 8192) as u32;
        let height_px = ((pt_h * scale).round() as i32).clamp(1, 8192) as u32;
        let key = RenderCacheKey {
            doc_generation: doc_gen,
            page_index,
            width_px,
            height_px,
        };

        if let Ok(mut guard) = self.cache.lock()
            && let Some(cached) = guard.get(&key)
        {
            return Ok((*cached).clone());
        }

        let (reply, rx) = mpsc::channel();
        self.queue
            .push_render(page_index, scale, request_gen, priority, latest, reply)?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn page_text_layout(&self, page_index: usize) -> Result<PageTextLayout> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(PdfCommand::GetPageTextLayout { page_index, reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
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
            .push_control(PdfCommand::GetPageLinks { page_index, reply })?;
        let dto = rx
            .recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))??;

        let current_gen = self.doc_generation.load(Ordering::SeqCst);
        if current_gen == doc_gen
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
        self.queue.push_control(PdfCommand::AddHighlight {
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
            .push_control(PdfCommand::ListHighlights { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn remove_highlight(&self, page_index: usize, highlight_index: usize) -> Result<bool> {
        let (reply, rx) = mpsc::channel();
        self.queue.push_control(PdfCommand::RemoveHighlight {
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
            .push_control(PdfCommand::SaveDocument { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn discard_unsaved(&self) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(PdfCommand::DiscardUnsaved { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn reload_from_disk(&self) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(PdfCommand::ReloadFromDisk { reply })?;
        rx.recv()
            .map_err(|_| MobiError::Internal("PDF worker dropped reply".into()))?
    }

    pub fn switch_document(&self, new_path: PathBuf) -> Result<ReloadOutcome> {
        let (reply, rx) = mpsc::channel();
        self.queue
            .push_control(PdfCommand::SwitchDocument { new_path, reply })?;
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
            .push_control(PdfCommand::HasUnsavedChanges { reply })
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

#[allow(clippy::too_many_arguments)]
fn run_worker(
    queue: Arc<WorkQueue>,
    mut path: PathBuf,
    mut doc: poppler::Document,
    mut content_hash: String,
    cache: Arc<Mutex<BoundedRenderCache>>,
    links_cache: Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    doc_generation: Arc<AtomicU64>,
    render_generation: Arc<AtomicU64>,
    self_write_guard: Arc<Mutex<Option<Instant>>>,
    unsaved_flag: Arc<AtomicBool>,
) {
    let mut has_unsaved = false;

    while let Some(cmd) = queue.pop_next(&render_generation) {
        match cmd {
            PdfCommand::GetMetadata { reply } => {
                let doc_gen = doc_generation.load(Ordering::SeqCst);
                let _ = reply.send(Ok(build_metadata(
                    &path,
                    &doc,
                    &content_hash,
                    doc_gen,
                    has_unsaved,
                )));
            }
            PdfCommand::GetOutline { reply } => {
                let outline = extract_outline(&doc);
                trim_os_heap();
                let _ = reply.send(Ok(outline));
            }
            PdfCommand::RenderPage {
                page_index,
                scale,
                request_gen,
                reply,
            } => {
                if request_gen != 0 && request_gen < render_generation.load(Ordering::SeqCst) {
                    let _ = reply.send(Err(MobiError::Pdf("stale render cancelled".into())));
                    continue;
                }
                let res = render_and_cache(
                    &doc,
                    page_index,
                    scale,
                    doc_generation.load(Ordering::SeqCst),
                    request_gen,
                    &render_generation,
                    &cache,
                );
                let _ = reply.send(res);
            }
            PdfCommand::GetPageTextLayout { page_index, reply } => {
                let res = match doc.page(page_index as i32) {
                    Some(page) => Ok(extract_page_text_layout(&page, page_index)),
                    None => Err(MobiError::PageOutOfRange(page_index)),
                };
                let _ = reply.send(res);
            }
            PdfCommand::GetPageLinks { page_index, reply } => {
                let res = match doc.page(page_index as i32) {
                    Some(page) => Ok(extract_page_links(&doc, &page, page_index)),
                    None => Err(MobiError::PageOutOfRange(page_index)),
                };
                let _ = reply.send(res);
            }
            PdfCommand::AddHighlight {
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
                                true
                            },
                        )
                    }
                    None => Err(MobiError::PageOutOfRange(page_index)),
                };
                let _ = reply.send(res);
            }
            PdfCommand::ListHighlights { reply } => {
                let _ = reply.send(Ok(list_document_highlights(&doc)));
            }
            PdfCommand::RemoveHighlight {
                page_index,
                highlight_index,
                reply,
            } => {
                let res = match doc.page(page_index as i32) {
                    Some(page) => {
                        remove_highlight_from_page(&page, highlight_index).inspect(|&removed| {
                            if removed {
                                has_unsaved = true;
                                unsaved_flag.store(true, Ordering::SeqCst);
                                if let Ok(mut guard) = cache.lock() {
                                    guard.invalidate_page(page_index);
                                }
                            }
                        })
                    }
                    None => Err(MobiError::PageOutOfRange(page_index)),
                };
                let _ = reply.send(res);
            }
            PdfCommand::SaveDocument { reply } => {
                let res = save_poppler_document(&doc, &path, &self_write_guard).map(|hash| {
                    content_hash = hash;
                    has_unsaved = false;
                    unsaved_flag.store(false, Ordering::SeqCst);
                    let doc_gen = doc_generation.load(Ordering::SeqCst);
                    build_metadata(&path, &doc, &content_hash, doc_gen, false)
                });
                let _ = reply.send(res);
            }
            PdfCommand::DiscardUnsaved { reply } => {
                let res = reload_doc_inner(
                    &path,
                    &mut doc,
                    &mut content_hash,
                    &cache,
                    &links_cache,
                    &doc_generation,
                    &mut has_unsaved,
                    &unsaved_flag,
                );
                let _ = reply.send(res);
            }
            PdfCommand::ReloadFromDisk { reply } => {
                let res = reload_doc_inner(
                    &path,
                    &mut doc,
                    &mut content_hash,
                    &cache,
                    &links_cache,
                    &doc_generation,
                    &mut has_unsaved,
                    &unsaved_flag,
                );
                let _ = reply.send(res);
            }
            PdfCommand::SwitchDocument { new_path, reply } => {
                let res = switch_doc_inner(
                    &mut path,
                    new_path,
                    &mut doc,
                    &mut content_hash,
                    &cache,
                    &links_cache,
                    &doc_generation,
                    &mut has_unsaved,
                    &unsaved_flag,
                );
                let _ = reply.send(res);
            }
            PdfCommand::HasUnsavedChanges { reply } => {
                let _ = reply.send(has_unsaved);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn switch_doc_inner(
    path: &mut PathBuf,
    new_path: PathBuf,
    doc: &mut poppler::Document,
    content_hash: &mut String,
    cache: &Arc<Mutex<BoundedRenderCache>>,
    links_cache: &Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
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
        links_cache,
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
    links_cache: &Arc<Mutex<HashMap<(u64, usize), PageLinksDto>>>,
    doc_generation: &Arc<AtomicU64>,
    has_unsaved: &mut bool,
    unsaved_flag: &Arc<AtomicBool>,
) -> Result<ReloadOutcome> {
    let (new_doc, new_hash) = open_poppler_document(path)?;
    *doc = new_doc;
    *content_hash = new_hash;
    *has_unsaved = false;
    unsaved_flag.store(false, Ordering::SeqCst);
    let new_gen = doc_generation.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut guard) = cache.lock() {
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

fn render_and_cache(
    doc: &poppler::Document,
    page_index: usize,
    scale: f64,
    doc_gen: u64,
    request_gen: u64,
    render_generation: &AtomicU64,
    cache: &Arc<Mutex<BoundedRenderCache>>,
) -> Result<RenderedPage> {
    if request_gen != 0 && request_gen < render_generation.load(Ordering::SeqCst) {
        return Err(MobiError::Pdf("stale render cancelled".into()));
    }

    let page = doc
        .page(page_index as i32)
        .ok_or(MobiError::PageOutOfRange(page_index))?;
    let (pt_w, pt_h) = page.size();
    let width_px = ((pt_w * scale).round() as i32).clamp(1, 8192) as u32;
    let height_px = ((pt_h * scale).round() as i32).clamp(1, 8192) as u32;
    let key = RenderCacheKey {
        doc_generation: doc_gen,
        page_index,
        width_px,
        height_px,
    };

    if let Ok(mut guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return Ok((*hit).clone());
    }

    let rendered = render_page_rgba(&page, scale)?;
    if request_gen != 0 && request_gen < render_generation.load(Ordering::SeqCst) {
        return Err(MobiError::Pdf("stale render cancelled".into()));
    }

    if let Ok(mut guard) = cache.lock() {
        guard.put(key, Arc::new(rendered.clone()));
    }
    Ok(rendered)
}

fn save_poppler_document(
    doc: &poppler::Document,
    target_path: &Path,
    self_write_guard: &Arc<Mutex<Option<Instant>>>,
) -> Result<String> {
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

    compute_file_sha256(target_path)
}

/// Verify the file looks complete (`%PDF-` header and `%%EOF` marker in trailer)
/// and open it with Poppler.
pub fn open_poppler_document(path: &Path) -> Result<(poppler::Document, String)> {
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
    let gbytes = glib::Bytes::from_owned(bytes);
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

    Ok((doc, hash))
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

fn build_metadata(
    path: &Path,
    doc: &poppler::Document,
    content_hash: &str,
    generation: u64,
    has_unsaved_changes: bool,
) -> DocumentMetadata {
    let page_count = doc.n_pages().max(0) as usize;
    let mut page_sizes = Vec::with_capacity(page_count);
    for idx in 0..page_count {
        let (width, height) = doc
            .page(idx as i32)
            .map(|p| p.size())
            .unwrap_or((612.0, 792.0));
        page_sizes.push(PageSize { width, height });
    }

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
