use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use notify::RecursiveMode;
use notify_debouncer_mini::new_debouncer;

use crate::error::{MobiError, Result};
use crate::keybinds::{KeybindManager, KeybindReloadReport};
use crate::pdf::PdfEngine;
use crate::pdf::document::{ReloadOutcome, is_pdf_file_ready};

/// Owns background file-watcher threads and stops them cleanly on drop.
pub struct WatcherHandles {
    stop_flag: Arc<AtomicBool>,
}

impl Drop for WatcherHandles {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

impl WatcherHandles {
    pub fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop_flag)
    }
}

impl Default for WatcherHandles {
    fn default() -> Self {
        Self::new()
    }
}

/// Watch a PDF file (via its parent directory so atomic renames and recreations
/// are detected reliably), wait for complete writes, and trigger `on_reload`.
pub fn spawn_pdf_watcher<F, E>(
    pdf_path: PathBuf,
    engine: PdfEngine,
    stop_flag: Arc<AtomicBool>,
    on_reload: F,
    on_error: E,
) -> Result<thread::JoinHandle<()>>
where
    F: Fn(ReloadOutcome) + Send + 'static,
    E: Fn(String) + Send + 'static,
{
    let watch_dir = pdf_path
        .parent()
        .ok_or_else(|| MobiError::Watcher("PDF path has no parent directory".into()))?
        .to_path_buf();
    let target_name = pdf_path
        .file_name()
        .map(|n| n.to_os_string())
        .ok_or_else(|| MobiError::Watcher("PDF path has no file name".into()))?;

    let (tx, rx) = mpsc::channel();
    let mut debouncer = new_debouncer(Duration::from_millis(180), tx)
        .map_err(|e| MobiError::Watcher(format!("failed to create PDF watcher: {e}")))?;

    debouncer
        .watcher()
        .watch(&watch_dir, RecursiveMode::NonRecursive)
        .map_err(|e| {
            MobiError::Watcher(format!(
                "failed to watch directory {}: {e}",
                watch_dir.display()
            ))
        })?;

    let handle = thread::Builder::new()
        .name("mobi-pdf-watcher".into())
        .spawn(move || {
            let _keep_debouncer_alive = debouncer;
            let mut last_hash = engine.content_hash();
            let mut last_stamp = engine.file_stamp();

            loop {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Ok(events)) => {
                        let relevant = events.iter().any(|ev| {
                            ev.path.file_name() == Some(target_name.as_os_str())
                        });
                        if !relevant || engine.is_recent_self_write() {
                            continue;
                        }

                        if !wait_for_pdf_ready(&pdf_path, &stop_flag) {
                            continue;
                        }

                        // Check latest hash computed on engine (may have completed asynchronously).
                        let engine_hash = engine.content_hash();
                        if !engine_hash.is_empty() {
                            last_hash = engine_hash;
                        }

                        let cur_stamp = std::fs::metadata(&pdf_path)
                            .map(|m| crate::pdf::DocumentFileStamp::from_metadata(&m))
                            .unwrap_or(last_stamp);
                        if cur_stamp == last_stamp && cur_stamp.file_size > 0 {
                            continue;
                        }

                        // Skip reload if bytes on disk match the known SHA-256 hash.
                        if !last_hash.is_empty()
                            && let Ok(new_hash) = crate::bookmarks::compute_file_sha256(&pdf_path)
                            && new_hash == last_hash
                        {
                            last_stamp = cur_stamp;
                            continue;
                        }

                        match reload_with_retries(&engine, &stop_flag) {
                            Ok(outcome) => {
                                last_hash = outcome.metadata.content_hash.clone();
                                last_stamp = engine.file_stamp();
                                on_reload(outcome);
                            }
                            Err(err) => {
                                on_error(format!("Live reload paused: {err}"));
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        on_error(format!("File watcher error: {err}"));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| MobiError::Watcher(format!("failed to spawn PDF watcher thread: {e}")))?;

    Ok(handle)
}

/// Watch `keybinds.conf` (via its parent directory) and hot-reload valid updates.
pub fn spawn_keybind_watcher<F>(
    keybinds_path: PathBuf,
    manager: KeybindManager,
    stop_flag: Arc<AtomicBool>,
    on_report: F,
) -> Result<thread::JoinHandle<()>>
where
    F: Fn(KeybindReloadReport) + Send + 'static,
{
    let watch_dir = keybinds_path
        .parent()
        .ok_or_else(|| MobiError::Watcher("keybinds path has no parent directory".into()))?
        .to_path_buf();
    let target_name = keybinds_path
        .file_name()
        .map(|n| n.to_os_string())
        .ok_or_else(|| MobiError::Watcher("keybinds path has no file name".into()))?;

    let (tx, rx) = mpsc::channel();
    let mut debouncer = new_debouncer(Duration::from_millis(160), tx)
        .map_err(|e| MobiError::Watcher(format!("failed to create keybind watcher: {e}")))?;

    debouncer
        .watcher()
        .watch(&watch_dir, RecursiveMode::NonRecursive)
        .map_err(|e| {
            MobiError::Watcher(format!(
                "failed to watch keybinds directory {}: {e}",
                watch_dir.display()
            ))
        })?;

    let handle = thread::Builder::new()
        .name("mobi-keybind-watcher".into())
        .spawn(move || {
            let _keep_debouncer_alive = debouncer;
            loop {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Ok(events)) => {
                        let relevant = events.iter().any(|ev| {
                            ev.path.file_name() == Some(target_name.as_os_str())
                        });
                        if !relevant {
                            continue;
                        }
                        let mut report = manager.reload_from_disk();
                        if !report.ok {
                            // Brief retry in case an editor was mid-write.
                            thread::sleep(Duration::from_millis(140));
                            let retry = manager.reload_from_disk();
                            if retry.ok {
                                report = retry;
                            }
                        }
                        on_report(report);
                    }
                    Ok(Err(err)) => {
                        on_report(KeybindReloadReport {
                            ok: false,
                            path: keybinds_path.display().to_string(),
                            rule_count: manager.snapshot().rules().len(),
                            error: Some(format!("keybind watcher error: {err}")),
                            single_bindings: manager.single_bindings(),
                        });
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| MobiError::Watcher(format!("failed to spawn keybind watcher thread: {e}")))?;

    Ok(handle)
}

fn wait_for_pdf_ready(path: &Path, stop_flag: &AtomicBool) -> bool {
    for _ in 0..15 {
        if stop_flag.load(Ordering::SeqCst) {
            return false;
        }
        if is_pdf_file_ready(path) {
            return true;
        }
        thread::sleep(Duration::from_millis(120));
    }
    false
}

fn reload_with_retries(engine: &PdfEngine, stop_flag: &AtomicBool) -> Result<ReloadOutcome> {
    let mut last_err = None;
    for attempt in 0..4 {
        if stop_flag.load(Ordering::SeqCst) {
            return Err(MobiError::Watcher("watcher stopped".into()));
        }
        match engine.reload_from_disk() {
            Ok(outcome) => return Ok(outcome),
            Err(err) => {
                last_err = Some(err);
                if attempt < 3 {
                    thread::sleep(Duration::from_millis(150 * (attempt + 1) as u64));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| MobiError::Watcher("reload failed".into())))
}
