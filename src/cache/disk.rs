use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::links::PageLinksDto;
use crate::pdf::{DocumentOutline, HighlightDto, PageSize, PageTextLayout};

pub const CACHE_FORMAT_VERSION: u32 = 1;
pub const DEFAULT_CACHE_MAX_DOCS: usize = 5;
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiskCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub invalidations: u64,
    pub evictions: u64,
    pub cached_documents: usize,
    pub total_bytes: u64,
    pub cached_pages: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheIndexEntry {
    cache_id: String,
    canonical_path: PathBuf,
    file_size: u64,
    modified_nanos: u128,
    content_sha256: String,
    last_accessed_ms: u128,
    bytes_on_disk: u64,
    cached_pages: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheIndex {
    version: u32,
    entries: Vec<CacheIndexEntry>,
}

impl Default for CacheIndex {
    fn default() -> Self {
        Self {
            version: CACHE_FORMAT_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DocManifest {
    version: u32,
    canonical_path: PathBuf,
    file_size: u64,
    modified_nanos: u128,
    content_sha256: String,
    page_count: usize,
    title: Option<String>,
    page_sizes: Vec<PageSize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VersionedPayload<T> {
    version: u32,
    data: T,
}

/// Document-level state restored cleanly from the L2 disk cache on open.
#[derive(Debug, Clone)]
pub struct CachedDocSnapshot {
    pub cache_id: String,
    pub content_sha256: String,
    pub page_sizes: Vec<PageSize>,
    pub outline: Option<DocumentOutline>,
    pub highlights: Option<Vec<HighlightDto>>,
}

struct AtomicCounters {
    hits: AtomicU64,
    misses: AtomicU64,
    invalidations: AtomicU64,
    evictions: AtomicU64,
    tmp_seq: AtomicU64,
}

impl Default for AtomicCounters {
    fn default() -> Self {
        Self {
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            invalidations: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            tmp_seq: AtomicU64::new(0),
        }
    }
}

struct CacheState {
    cache_dir: PathBuf,
    max_documents: usize,
    max_bytes: u64,
    index: CacheIndex,
    /// Tracks active `(cache_id -> current doc_generation)` or byte accounting helpers.
    active_ids: HashMap<PathBuf, String>,
}

enum CacheWriteOp {
    StoreDocSizes {
        cache_id: String,
        page_sizes: Vec<PageSize>,
        title: Option<String>,
    },
    StoreOutline {
        cache_id: String,
        outline: DocumentOutline,
    },
    StoreHighlights {
        cache_id: String,
        highlights: Vec<HighlightDto>,
    },
    StorePageText {
        cache_id: String,
        layout: PageTextLayout,
    },
    StorePageLinks {
        cache_id: String,
        links: PageLinksDto,
    },
    Flush(mpsc::Sender<()>),
    Shutdown,
}

struct WriterGuard {
    tx: Option<mpsc::SyncSender<CacheWriteOp>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for WriterGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(CacheWriteOp::Shutdown);
            drop(tx);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Persistent XDG L2 disk cache (`$XDG_CACHE_HOME/mobi/`).
/// Stores serializable derived metadata/outline/highlights/text/links without PDF bitmaps.
pub struct DiskCache {
    enabled: bool,
    state: Arc<Mutex<CacheState>>,
    counters: Arc<AtomicCounters>,
    write_tx: mpsc::SyncSender<CacheWriteOp>,
    _writer: Mutex<WriterGuard>,
}

impl DiskCache {
    pub fn open(
        cache_dir: PathBuf,
        enabled: bool,
        max_documents: usize,
        max_bytes: u64,
    ) -> Arc<Self> {
        let counters = Arc::new(AtomicCounters::default());
        let index = if enabled {
            let _ = std::fs::create_dir_all(cache_dir.join("docs"));
            load_or_reset_index(&cache_dir.join("index.json"))
        } else {
            CacheIndex::default()
        };

        let mut active_ids = HashMap::new();
        for entry in &index.entries {
            active_ids.insert(entry.canonical_path.clone(), entry.cache_id.clone());
        }

        let state = Arc::new(Mutex::new(CacheState {
            cache_dir,
            max_documents: max_documents.max(1),
            max_bytes: max_bytes.max(1024 * 1024),
            index,
            active_ids,
        }));

        let (tx, rx) = mpsc::sync_channel::<CacheWriteOp>(256);
        let bg_state = Arc::clone(&state);
        let bg_counters = Arc::clone(&counters);
        let handle = thread::Builder::new()
            .name("mobi-disk-cache".into())
            .spawn(move || {
                while let Ok(op) = rx.recv() {
                    match op {
                        CacheWriteOp::Flush(reply) => {
                            let _ = reply.send(());
                        }
                        CacheWriteOp::Shutdown => break,
                        other => apply_write_op(&bg_state, &bg_counters, other),
                    }
                }
            })
            .ok();

        Arc::new(Self {
            enabled,
            state,
            counters,
            write_tx: tx.clone(),
            _writer: Mutex::new(WriterGuard {
                tx: Some(tx),
                handle,
            }),
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Validate or create a cache slot when opening or switching to a document.
    /// Returns `Some(CachedDocSnapshot)` on a valid hit, or `None` alongside a freshly allocated `cache_id`.
    pub fn prepare_document(
        &self,
        canonical_path: &Path,
        file_size: u64,
        modified_nanos: u128,
        content_sha256: &str,
        page_count: usize,
        title: Option<String>,
    ) -> (String, Option<CachedDocSnapshot>) {
        if !self.enabled {
            return (String::new(), None);
        }

        let Ok(mut guard) = self.state.lock() else {
            return (String::new(), None);
        };

        // Match by exact canonical path first, else fall back to matching SHA-256 + file size (rename/move).
        let matched_idx = guard
            .index
            .entries
            .iter()
            .position(|e| e.canonical_path == canonical_path)
            .or_else(|| {
                if content_sha256.is_empty() {
                    None
                } else {
                    guard.index.entries.iter().position(|e| {
                        e.content_sha256 == content_sha256 && e.file_size == file_size
                    })
                }
            });

        if let Some(idx) = matched_idx {
            let entry = guard.index.entries[idx].clone();
            let doc_dir = guard.cache_dir.join("docs").join(&entry.cache_id);
            let manifest: Option<DocManifest> = read_json_checked(&doc_dir.join("manifest.json"));

            let valid = manifest.as_ref().is_some_and(|m| {
                m.version == CACHE_FORMAT_VERSION
                    && m.file_size == file_size
                    && m.modified_nanos == modified_nanos
                    && m.page_count == page_count
                    && (content_sha256.is_empty()
                        || m.content_sha256.is_empty()
                        || m.content_sha256 == content_sha256)
            });

            if valid {
                let mut m = manifest.expect("checked valid manifest");
                let mut changed = false;
                if m.canonical_path != canonical_path {
                    m.canonical_path = canonical_path.to_path_buf();
                    changed = true;
                }
                if m.content_sha256.is_empty() && !content_sha256.is_empty() {
                    m.content_sha256 = content_sha256.to_string();
                    changed = true;
                }
                if changed {
                    let _ = write_json_atomic(
                        &doc_dir.join("manifest.json"),
                        &m,
                        &self.counters.tmp_seq,
                    );
                }

                let now = now_millis();
                guard.index.entries[idx].canonical_path = canonical_path.to_path_buf();
                guard.index.entries[idx].last_accessed_ms = now;
                if !content_sha256.is_empty() {
                    guard.index.entries[idx].content_sha256 = content_sha256.to_string();
                }
                guard
                    .active_ids
                    .insert(canonical_path.to_path_buf(), entry.cache_id.clone());
                let _ = save_index_locked(&guard, &self.counters.tmp_seq);

                let outline = read_versioned_json::<DocumentOutline>(&doc_dir.join("outline.json"));
                let highlights =
                    read_versioned_json::<Vec<HighlightDto>>(&doc_dir.join("highlights.json"));

                self.counters.hits.fetch_add(1, Ordering::Relaxed);
                return (
                    entry.cache_id,
                    Some(CachedDocSnapshot {
                        cache_id: m.canonical_path.display().to_string(),
                        content_sha256: m.content_sha256,
                        page_sizes: m.page_sizes,
                        outline,
                        highlights,
                    }),
                );
            }

            // Stale or corrupted cache entry: remove safely and count invalidation.
            remove_doc_dir(&doc_dir);
            guard.index.entries.remove(idx);
            self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        }

        self.counters.misses.fetch_add(1, Ordering::Relaxed);
        let cache_id = make_doc_cache_id(canonical_path);
        let doc_dir = guard.cache_dir.join("docs").join(&cache_id);
        let _ = std::fs::create_dir_all(doc_dir.join("pages"));

        let manifest = DocManifest {
            version: CACHE_FORMAT_VERSION,
            canonical_path: canonical_path.to_path_buf(),
            file_size,
            modified_nanos,
            content_sha256: content_sha256.to_string(),
            page_count,
            title,
            page_sizes: Vec::new(),
        };
        let manifest_bytes =
            write_json_atomic(&doc_dir.join("manifest.json"), &manifest, &self.counters.tmp_seq)
                .unwrap_or(0);

        guard
            .index
            .entries
            .retain(|e| e.cache_id != cache_id && e.canonical_path != canonical_path);
        guard.index.entries.push(CacheIndexEntry {
            cache_id: cache_id.clone(),
            canonical_path: canonical_path.to_path_buf(),
            file_size,
            modified_nanos,
            content_sha256: content_sha256.to_string(),
            last_accessed_ms: now_millis(),
            bytes_on_disk: manifest_bytes,
            cached_pages: 0,
        });
        guard
            .active_ids
            .insert(canonical_path.to_path_buf(), cache_id.clone());

        enforce_budgets_locked(&mut guard, &self.counters, Some(&cache_id));
        let _ = save_index_locked(&guard, &self.counters.tmp_seq);

        (cache_id, None)
    }

    /// Reconcile a freshly computed SHA-256 into the manifest & index (updating rename/move recovery).
    pub fn update_doc_hash(&self, cache_id: &str, canonical_path: &Path, content_sha256: &str) {
        if !self.enabled || cache_id.is_empty() || content_sha256.is_empty() {
            return;
        }
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let doc_dir = guard.cache_dir.join("docs").join(cache_id);
        let manifest_path = doc_dir.join("manifest.json");
        if let Some(mut manifest) = read_json_checked::<DocManifest>(&manifest_path) {
            manifest.content_sha256 = content_sha256.to_string();
            let _ = write_json_atomic(&manifest_path, &manifest, &self.counters.tmp_seq);
        }
        if let Some(entry) = guard
            .index
            .entries
            .iter_mut()
            .find(|e| e.cache_id == cache_id || e.canonical_path == canonical_path)
        {
            entry.content_sha256 = content_sha256.to_string();
            let _ = save_index_locked(&guard, &self.counters.tmp_seq);
        }
    }

    /// Invalidate a document cleanly on external PDF replacement / reload.
    pub fn invalidate_document(&self, canonical_path: &Path, cache_id: &str) {
        if !self.enabled {
            return;
        }
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let mut removed = false;
        let ids: Vec<String> = guard
            .index
            .entries
            .iter()
            .filter(|e| (!cache_id.is_empty() && e.cache_id == cache_id) || e.canonical_path == canonical_path)
            .map(|e| e.cache_id.clone())
            .collect();
        for id in ids {
            remove_doc_dir(&guard.cache_dir.join("docs").join(&id));
            removed = true;
        }
        guard.index.entries.retain(|e| {
            (cache_id.is_empty() || e.cache_id != cache_id) && e.canonical_path != canonical_path
        });
        guard.active_ids.remove(canonical_path);
        if removed {
            self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
            let _ = save_index_locked(&guard, &self.counters.tmp_seq);
        }
    }

    /// Remove cached highlights for a document when annotations are dirtied/edited.
    pub fn invalidate_highlights(&self, cache_id: &str) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        if let Ok(guard) = self.state.lock() {
            let path = guard
                .cache_dir
                .join("docs")
                .join(cache_id)
                .join("highlights.json");
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn load_page_text(&self, cache_id: &str, page_index: usize) -> Option<PageTextLayout> {
        if !self.enabled || cache_id.is_empty() {
            return None;
        }
        let doc_dir = self.state.lock().ok()?.cache_dir.join("docs").join(cache_id);
        let path = doc_dir.join("pages").join(format!("{page_index}.text.json"));
        match read_versioned_json::<PageTextLayout>(&path) {
            Some(layout) if layout.page == page_index => {
                self.counters.hits.fetch_add(1, Ordering::Relaxed);
                Some(layout)
            }
            Some(_) => {
                let _ = std::fs::remove_file(path);
                self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
                None
            }
            None => {
                if path.exists() {
                    let _ = std::fs::remove_file(path);
                    self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.counters.misses.fetch_add(1, Ordering::Relaxed);
                }
                None
            }
        }
    }

    pub fn load_page_links(&self, cache_id: &str, page_index: usize) -> Option<PageLinksDto> {
        if !self.enabled || cache_id.is_empty() {
            return None;
        }
        let doc_dir = self.state.lock().ok()?.cache_dir.join("docs").join(cache_id);
        let path = doc_dir.join("pages").join(format!("{page_index}.links.json"));
        match read_versioned_json::<PageLinksDto>(&path) {
            Some(links) if links.page == page_index => {
                self.counters.hits.fetch_add(1, Ordering::Relaxed);
                Some(links)
            }
            Some(_) => {
                let _ = std::fs::remove_file(path);
                self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
                None
            }
            None => {
                if path.exists() {
                    let _ = std::fs::remove_file(path);
                    self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.counters.misses.fetch_add(1, Ordering::Relaxed);
                }
                None
            }
        }
    }

    pub fn store_page_sizes_async(
        &self,
        cache_id: &str,
        page_sizes: Vec<PageSize>,
        title: Option<String>,
    ) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        let _ = self.write_tx.try_send(CacheWriteOp::StoreDocSizes {
            cache_id: cache_id.to_string(),
            page_sizes,
            title,
        });
    }

    pub fn store_outline_async(&self, cache_id: &str, outline: DocumentOutline) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        let _ = self.write_tx.try_send(CacheWriteOp::StoreOutline {
            cache_id: cache_id.to_string(),
            outline,
        });
    }

    pub fn store_highlights_async(&self, cache_id: &str, highlights: Vec<HighlightDto>) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        let _ = self.write_tx.try_send(CacheWriteOp::StoreHighlights {
            cache_id: cache_id.to_string(),
            highlights,
        });
    }

    pub fn store_page_text_async(&self, cache_id: &str, layout: PageTextLayout) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        let _ = self.write_tx.try_send(CacheWriteOp::StorePageText {
            cache_id: cache_id.to_string(),
            layout,
        });
    }

    pub fn store_page_links_async(&self, cache_id: &str, links: PageLinksDto) {
        if !self.enabled || cache_id.is_empty() {
            return;
        }
        let _ = self.write_tx.try_send(CacheWriteOp::StorePageLinks {
            cache_id: cache_id.to_string(),
            links,
        });
    }

    /// Block until all queued background disk-cache writes have finished (primarily for tests).
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.write_tx.send(CacheWriteOp::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
        }
    }

    pub fn stats(&self) -> DiskCacheStats {
        let (cached_documents, total_bytes, cached_pages) = self
            .state
            .lock()
            .map(|g| {
                let docs = g.index.entries.len();
                let bytes: u64 = g.index.entries.iter().map(|e| e.bytes_on_disk).sum();
                let pages: usize = g.index.entries.iter().map(|e| e.cached_pages).sum();
                (docs, bytes, pages)
            })
            .unwrap_or((0, 0, 0));

        DiskCacheStats {
            hits: self.counters.hits.load(Ordering::Relaxed),
            misses: self.counters.misses.load(Ordering::Relaxed),
            invalidations: self.counters.invalidations.load(Ordering::Relaxed),
            evictions: self.counters.evictions.load(Ordering::Relaxed),
            cached_documents,
            total_bytes,
            cached_pages,
        }
    }
}

fn apply_write_op(
    state: &Arc<Mutex<CacheState>>,
    counters: &Arc<AtomicCounters>,
    op: CacheWriteOp,
) {
    let Ok(mut guard) = state.lock() else {
        return;
    };

    let target_id = match &op {
        CacheWriteOp::StoreDocSizes { cache_id, .. }
        | CacheWriteOp::StoreOutline { cache_id, .. }
        | CacheWriteOp::StoreHighlights { cache_id, .. }
        | CacheWriteOp::StorePageText { cache_id, .. }
        | CacheWriteOp::StorePageLinks { cache_id, .. } => cache_id.clone(),
        CacheWriteOp::Flush(_) | CacheWriteOp::Shutdown => return,
    };

    if !guard.index.entries.iter().any(|e| e.cache_id == target_id) {
        return;
    }

    let doc_dir = guard.cache_dir.join("docs").join(&target_id);
    let _ = std::fs::create_dir_all(doc_dir.join("pages"));
    let mut added_page = false;

    match op {
        CacheWriteOp::StoreDocSizes {
            page_sizes, title, ..
        } => {
            let mp = doc_dir.join("manifest.json");
            if let Some(mut manifest) = read_json_checked::<DocManifest>(&mp) {
                manifest.page_sizes = page_sizes;
                if title.is_some() {
                    manifest.title = title;
                }
                let _ = write_json_atomic(&mp, &manifest, &counters.tmp_seq);
            }
        }
        CacheWriteOp::StoreOutline { outline, .. } => {
            let payload = VersionedPayload {
                version: CACHE_FORMAT_VERSION,
                data: outline,
            };
            let _ = write_json_atomic(&doc_dir.join("outline.json"), &payload, &counters.tmp_seq);
        }
        CacheWriteOp::StoreHighlights { highlights, .. } => {
            let payload = VersionedPayload {
                version: CACHE_FORMAT_VERSION,
                data: highlights,
            };
            let _ =
                write_json_atomic(&doc_dir.join("highlights.json"), &payload, &counters.tmp_seq);
        }
        CacheWriteOp::StorePageText { layout, .. } => {
            let p = doc_dir.join("pages").join(format!("{}.text.json", layout.page));
            added_page = !p.exists();
            let payload = VersionedPayload {
                version: CACHE_FORMAT_VERSION,
                data: layout,
            };
            let _ = write_json_atomic(&p, &payload, &counters.tmp_seq);
        }
        CacheWriteOp::StorePageLinks { links, .. } => {
            let p = doc_dir.join("pages").join(format!("{}.links.json", links.page));
            let payload = VersionedPayload {
                version: CACHE_FORMAT_VERSION,
                data: links,
            };
            let _ = write_json_atomic(&p, &payload, &counters.tmp_seq);
        }
        CacheWriteOp::Flush(_) | CacheWriteOp::Shutdown => {}
    }

    let dir_bytes = measure_dir_bytes(&doc_dir);
    if let Some(entry) = guard
        .index
        .entries
        .iter_mut()
        .find(|e| e.cache_id == target_id)
    {
        entry.bytes_on_disk = dir_bytes;
        entry.last_accessed_ms = now_millis();
        if added_page {
            entry.cached_pages += 1;
        }
    }

    enforce_budgets_locked(&mut guard, counters, Some(&target_id));
    let _ = save_index_locked(&guard, &counters.tmp_seq);
}

fn enforce_budgets_locked(
    guard: &mut CacheState,
    counters: &AtomicCounters,
    protect_id: Option<&str>,
) {
    guard
        .index
        .entries
        .sort_by_key(|a| std::cmp::Reverse(a.last_accessed_ms));

    // Drop oldest entries beyond max_documents.
    while guard.index.entries.len() > guard.max_documents {
        if let Some(victim) = guard.index.entries.pop() {
            remove_doc_dir(&guard.cache_dir.join("docs").join(&victim.cache_id));
            guard.active_ids.remove(&victim.canonical_path);
            counters.evictions.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Enforce disk byte budget by evicting LRU documents (keeping >=1 active doc if possible).
    loop {
        let total: u64 = guard.index.entries.iter().map(|e| e.bytes_on_disk).sum();
        if total <= guard.max_bytes || guard.index.entries.len() <= 1 {
            break;
        }
        let victim_idx = guard
            .index
            .entries
            .iter()
            .rposition(|e| protect_id != Some(e.cache_id.as_str()));
        let Some(idx) = victim_idx else {
            break;
        };
        let victim = guard.index.entries.remove(idx);
        remove_doc_dir(&guard.cache_dir.join("docs").join(&victim.cache_id));
        guard.active_ids.remove(&victim.canonical_path);
        counters.evictions.fetch_add(1, Ordering::Relaxed);
    }
}

fn load_or_reset_index(path: &Path) -> CacheIndex {
    let Ok(bytes) = std::fs::read(path) else {
        return CacheIndex::default();
    };
    match serde_json::from_slice::<CacheIndex>(&bytes) {
        Ok(idx) if idx.version == CACHE_FORMAT_VERSION => idx,
        _ => CacheIndex::default(),
    }
}

fn save_index_locked(guard: &CacheState, tmp_seq: &AtomicU64) -> std::io::Result<u64> {
    write_json_atomic(&guard.cache_dir.join("index.json"), &guard.index, tmp_seq)
}

fn write_json_atomic<T: Serialize>(
    path: &Path,
    value: &T,
    tmp_seq: &AtomicU64,
) -> std::io::Result<u64> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = tmp_seq.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    let len = bytes.len() as u64;
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.flush()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(len)
}

fn read_json_checked<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice::<T>(&bytes).ok()
}

fn read_versioned_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let payload: VersionedPayload<T> = read_json_checked(path)?;
    if payload.version != CACHE_FORMAT_VERSION {
        return None;
    }
    Some(payload.data)
}

fn make_doc_cache_id(canonical_path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical_path.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn remove_doc_dir(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

fn measure_dir_bytes(path: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total = total.saturating_add(measure_dir_bytes(&entry.path()));
        } else {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}
