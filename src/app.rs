use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use crate::bookmarks::{BookmarkEntryDto, BookmarkPosition, BookmarkStore};
use crate::cache::DiskCache;
use crate::cli::{LaunchConfig, validate_pdf_path};
use crate::config::{AppPaths, AppSettings};
use crate::detach::StartupNotifier;
use crate::error::{MobiError, Result};
use crate::history::{HistoryEntry, HistoryStore, ReadingPosition};
use crate::keybinds::{
    DispatchResult, HighlightColor, KeyChord, KeyDispatcher, KeyInput, KeybindManager,
    KeybindReloadReport,
};
use crate::links::{PageLinksDto, generate_hint_labels, open_external_url};
use crate::pdf::annotations::{HighlightDto, TopDownRect};
use crate::pdf::{
    DocumentMetadata, DocumentOutline, LAZY_SCAN_PAGE_THRESHOLD, PageSize, PageTextLayout,
    PdfEngine, ReloadOutcome, TileRect,
};
use crate::watcher::{WatcherHandles, spawn_keybind_watcher, spawn_pdf_watcher};

#[derive(Debug, Clone, Serialize)]
pub struct ViewerSettingsDto {
    pub default_zoom: f64,
    pub min_zoom: f64,
    pub max_zoom: f64,
    pub zoom_step: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InitialViewerPayload {
    pub metadata: DocumentMetadata,
    pub outline: DocumentOutline,
    pub has_explicit_page: bool,
    pub initial_page: usize,
    pub initial_position: Option<ReadingPosition>,
    pub bookmarks: Vec<BookmarkEntryDto>,
    pub highlights: Vec<HighlightDto>,
    pub history: Vec<HistoryEntry>,
    pub keybind_report: KeybindReloadReport,
    pub settings: ViewerSettingsDto,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchDocumentPayload {
    pub metadata: DocumentMetadata,
    pub outline: DocumentOutline,
    pub initial_position: Option<ReadingPosition>,
    pub bookmarks: Vec<BookmarkEntryDto>,
    pub highlights: Vec<HighlightDto>,
    pub history: Vec<HistoryEntry>,
}

pub struct AppState {
    pub engine: PdfEngine,
    pub canonical_path: Mutex<PathBuf>,
    pub content_hash: Mutex<String>,
    pub keybinds: KeybindManager,
    pub initial_keybind_report: KeybindReloadReport,
    pub dispatcher: Mutex<KeyDispatcher>,
    pub bookmarks: Mutex<BookmarkStore>,
    pub history: Mutex<HistoryStore>,
    pub settings: AppSettings,
    pub has_explicit_page: bool,
    pub initial_page: usize,
    pub force_closing: AtomicBool,
    pub watchers: Mutex<Option<WatcherHandles>>,
    pub pdf_watcher_stop: Mutex<Option<Arc<AtomicBool>>>,
}

#[tauri::command]
fn report_frontend_error(message: String) {
    log::error!("frontend: {message}");
}

#[derive(Debug, Clone, Serialize)]
pub struct PageSizesUpdatePayload {
    pub generation: u64,
    pub page_sizes: Vec<PageSize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HighlightsUpdatePayload {
    pub generation: u64,
    pub highlights: Vec<HighlightDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentIdentityPayload {
    pub generation: u64,
    pub content_hash: String,
    pub bookmarks: Vec<BookmarkEntryDto>,
    pub initial_position: Option<ReadingPosition>,
    pub history: Vec<HistoryEntry>,
}

fn spawn_deferred_hash_reconcile(
    app: &tauri::AppHandle,
    engine: &PdfEngine,
    title: Option<String>,
) {
    let app_hash = app.clone();
    engine.ensure_content_hash_async(move |doc_gen, hash| {
        let st = app_hash.state::<AppState>();
        if st.engine.doc_generation() != doc_gen {
            return;
        }
        if let Ok(mut guard) = st.content_hash.lock() {
            *guard = hash.clone();
        }
        let cur_path = st
            .canonical_path
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let bookmarks = if let Ok(mut store) = st.bookmarks.lock() {
            let _ = store.register_document(&cur_path, &hash);
            store.list_bookmarks(&cur_path, &hash)
        } else {
            Vec::new()
        };
        let (history, recovered_pos) = if let Ok(mut hist) = st.history.lock() {
            let _ = hist.record_open_with_hash(&cur_path, title.clone(), Some(hash.clone()));
            let pos = hist.get_position(&cur_path, Some(&hash));
            (hist.entries().to_vec(), pos)
        } else {
            (Vec::new(), None)
        };
        let _ = app_hash.emit(
            "document-identity-updated",
            DocumentIdentityPayload {
                generation: doc_gen,
                content_hash: hash,
                bookmarks,
                initial_position: recovered_pos,
                history,
            },
        );
    });
}

fn spawn_deferred_document_scans(
    app: &tauri::AppHandle,
    engine: &PdfEngine,
    metadata: &mut DocumentMetadata,
    focus_page: usize,
    defer_highlights: bool,
) {
    if metadata.content_hash.is_empty() {
        spawn_deferred_hash_reconcile(app, engine, metadata.title.clone());
    }
    if !metadata.sizes_exact && metadata.page_count > 0 {
        if focus_page > 0
            && focus_page < metadata.page_sizes.len()
            && let Ok(exact_focus) = engine.ensure_page_size(focus_page)
        {
            metadata.page_sizes[focus_page] = exact_focus;
        }
        let app_sizes = app.clone();
        let _ = engine.collect_all_page_sizes_async(focus_page, move |doc_gen, page_sizes| {
            let _ = app_sizes.emit(
                "page-sizes-updated",
                PageSizesUpdatePayload {
                    generation: doc_gen,
                    page_sizes,
                },
            );
        });
    }

    if defer_highlights {
        let app_hl = app.clone();
        let _ = engine.list_highlights_async(move |doc_gen, _seq, highlights| {
            let _ = app_hl.emit(
                "highlights-updated",
                HighlightsUpdatePayload {
                    generation: doc_gen,
                    highlights,
                },
            );
        });
    }

    let _ = engine.start_search_index_async(None::<fn(u64)>);
}

#[tauri::command]
fn init_viewer(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<InitialViewerPayload> {
    let mut metadata = state.engine.metadata()?;
    let (outline, needs_auto_outline) = state.engine.native_outline_or_defer()?;
    if needs_auto_outline {
        let app_handle = app.clone();
        let _ = state.engine.detect_auto_outline_async(move |auto_outline| {
            let _ = app_handle.emit("outline-updated", auto_outline);
        });
    }

    if let Ok(mut guard) = state.content_hash.lock() {
        *guard = metadata.content_hash.clone();
    }

    let bookmarks = state
        .bookmarks
        .lock()
        .map_err(|_| MobiError::Internal("bookmark store lock poisoned".into()))
        .map(|store| {
            let path = state
                .canonical_path
                .lock()
                .map(|p| p.clone())
                .unwrap_or_else(|p| p.into_inner().clone());
            store.list_bookmarks(&path, &metadata.content_hash)
        })?;

    let initial_page = state
        .initial_page
        .min(metadata.page_count.saturating_sub(1));
    let current_path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let (history, saved_pos) = state
        .history
        .lock()
        .map(|h| {
            let pos = if state.has_explicit_page {
                None
            } else {
                h.get_position(&current_path, Some(&metadata.content_hash))
            };
            (h.entries().to_vec(), pos)
        })
        .unwrap_or_default();

    let focus_page = if state.has_explicit_page {
        initial_page
    } else {
        saved_pos
            .as_ref()
            .map(|p| p.page)
            .unwrap_or(initial_page)
            .min(metadata.page_count.saturating_sub(1))
    };

    let cached_hl = state.engine.cached_highlights_fast();
    let defer_highlights = cached_hl.is_none() && metadata.page_count > LAZY_SCAN_PAGE_THRESHOLD;
    let highlights = if let Some(h) = cached_hl {
        h
    } else if defer_highlights {
        Vec::new()
    } else {
        state.engine.list_highlights()?
    };

    spawn_deferred_document_scans(
        &app,
        &state.engine,
        &mut metadata,
        focus_page,
        defer_highlights,
    );

    Ok(InitialViewerPayload {
        metadata,
        outline,
        has_explicit_page: state.has_explicit_page,
        initial_page,
        initial_position: saved_pos,
        bookmarks,
        highlights,
        history,
        keybind_report: state.initial_keybind_report.clone(),
        settings: ViewerSettingsDto {
            default_zoom: state.settings.default_zoom,
            min_zoom: state.settings.min_zoom,
            max_zoom: state.settings.max_zoom,
            zoom_step: state.settings.zoom_step,
        },
    })
}

#[tauri::command]
fn bump_render_generation(state: tauri::State<'_, AppState>) -> u64 {
    state.engine.bump_render_generation()
}

#[tauri::command]
fn set_render_focus(
    state: tauri::State<'_, AppState>,
    page_index: usize,
    scale: f64,
    render_gen: u64,
) {
    state.engine.set_render_focus(page_index, scale, render_gen);
}

#[tauri::command]
fn get_closest_cached_scale(
    state: tauri::State<'_, AppState>,
    doc_gen: u64,
    page_index: usize,
    scale: f64,
    width_pt: f64,
    height_pt: f64,
) -> Option<f64> {
    state
        .engine
        .closest_cached_scale(doc_gen, page_index, scale, width_pt, height_pt)
}

#[tauri::command]
async fn render_page(
    state: tauri::State<'_, AppState>,
    page_index: usize,
    scale: f64,
    width_pt: f64,
    height_pt: f64,
    render_gen: u64,
    priority: Option<u8>,
) -> Result<tauri::ipc::Response> {
    let engine = state.engine.clone();
    let prio = priority.unwrap_or(0);
    let rendered = tauri::async_runtime::spawn_blocking(move || {
        engine.render_page_with_priority(page_index, scale, width_pt, height_pt, render_gen, prio)
    })
    .await
    .map_err(|e| MobiError::Internal(format!("render task failed: {e}")))??;

    Ok(tauri::ipc::Response::new(Arc::unwrap_or_clone(
        rendered.packed_rgba,
    )))
}

#[tauri::command]
async fn get_page_text_layout(
    state: tauri::State<'_, AppState>,
    page_index: usize,
) -> Result<PageTextLayout> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.page_text_layout(page_index))
        .await
        .map_err(|e| MobiError::Internal(format!("text layout task failed: {e}")))?
}

#[tauri::command]
async fn get_page_links(
    state: tauri::State<'_, AppState>,
    page_index: usize,
) -> Result<PageLinksDto> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.page_links(page_index))
        .await
        .map_err(|e| MobiError::Internal(format!("page links task failed: {e}")))?
}

#[tauri::command]
fn generate_link_hints(count: usize) -> Vec<String> {
    generate_hint_labels(count)
}

#[tauri::command]
async fn open_external_link(url: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || open_external_url(&url))
        .await
        .map_err(|e| MobiError::Internal(format!("external link task failed: {e}")))?
}

#[tauri::command]
fn dispatch_key_event(
    state: tauri::State<'_, AppState>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
) -> DispatchResult {
    let Some(chord) = normalize_dom_chord(ctrl, alt, shift, &key) else {
        return DispatchResult::NoMatch;
    };
    let keymap = state.keybinds.snapshot();
    let mut dispatcher = state
        .dispatcher
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    dispatcher.feed(chord, &keymap)
}

#[tauri::command]
async fn add_highlight(
    state: tauri::State<'_, AppState>,
    page_index: usize,
    rects: Vec<TopDownRect>,
    selected_text: String,
    color: HighlightColor,
) -> Result<Vec<HighlightDto>> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.add_highlight(page_index, rects, selected_text, color)?;
        engine.list_highlights()
    })
    .await
    .map_err(|e| MobiError::Internal(format!("highlight task failed: {e}")))?
}

#[tauri::command]
async fn list_highlights(state: tauri::State<'_, AppState>) -> Result<Vec<HighlightDto>> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.list_highlights())
        .await
        .map_err(|e| MobiError::Internal(format!("list highlights task failed: {e}")))?
}

#[tauri::command]
async fn remove_highlight(
    state: tauri::State<'_, AppState>,
    page_index: usize,
    highlight_index: usize,
) -> Result<Vec<HighlightDto>> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.remove_highlight(page_index, highlight_index)?;
        engine.list_highlights()
    })
    .await
    .map_err(|e| MobiError::Internal(format!("remove highlight task failed: {e}")))?
}

#[tauri::command]
async fn save_document(state: tauri::State<'_, AppState>) -> Result<DocumentMetadata> {
    let engine = state.engine.clone();
    let meta = tauri::async_runtime::spawn_blocking(move || engine.save_document())
        .await
        .map_err(|e| MobiError::Internal(format!("save task failed: {e}")))??;

    if let Ok(mut guard) = state.content_hash.lock() {
        *guard = meta.content_hash.clone();
    }
    if let Ok(mut store) = state.bookmarks.lock() {
        let path = state
            .canonical_path
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let _ = store.register_document(&path, &meta.content_hash);
    }

    Ok(meta)
}

#[tauri::command]
async fn discard_changes(state: tauri::State<'_, AppState>) -> Result<ReloadOutcome> {
    let engine = state.engine.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || engine.discard_unsaved())
        .await
        .map_err(|e| MobiError::Internal(format!("discard task failed: {e}")))??;

    if let Ok(mut guard) = state.content_hash.lock() {
        *guard = outcome.metadata.content_hash.clone();
    }
    Ok(outcome)
}

#[tauri::command]
fn set_bookmark(
    state: tauri::State<'_, AppState>,
    letter: char,
    page: usize,
    y_ratio: f64,
    x_ratio: f64,
    zoom: f64,
) -> Result<BookmarkPosition> {
    let path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let hash = state
        .content_hash
        .lock()
        .map(|h| h.clone())
        .unwrap_or_else(|h| h.into_inner().clone());
    let mut store = state
        .bookmarks
        .lock()
        .map_err(|_| MobiError::Internal("bookmark store lock poisoned".into()))?;
    store.set_bookmark(
        &path,
        &hash,
        letter,
        BookmarkPosition {
            page,
            y_ratio,
            x_ratio,
            zoom,
            updated_at: 0,
        },
    )
}

#[tauri::command]
fn jump_bookmark(
    state: tauri::State<'_, AppState>,
    letter: char,
) -> Result<Option<BookmarkPosition>> {
    let path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let hash = state
        .content_hash
        .lock()
        .map(|h| h.clone())
        .unwrap_or_else(|h| h.into_inner().clone());
    let mut store = state
        .bookmarks
        .lock()
        .map_err(|_| MobiError::Internal("bookmark store lock poisoned".into()))?;
    store.get_bookmark(&path, &hash, letter)
}

#[tauri::command]
fn list_bookmarks(state: tauri::State<'_, AppState>) -> Vec<BookmarkEntryDto> {
    let path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let hash = state
        .content_hash
        .lock()
        .map(|h| h.clone())
        .unwrap_or_else(|h| h.into_inner().clone());
    state
        .bookmarks
        .lock()
        .map(|store| store.list_bookmarks(&path, &hash))
        .unwrap_or_default()
}

#[tauri::command]
fn delete_bookmark(
    state: tauri::State<'_, AppState>,
    letter: char,
) -> Result<Vec<BookmarkEntryDto>> {
    let path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let hash = state
        .content_hash
        .lock()
        .map(|h| h.clone())
        .unwrap_or_else(|h| h.into_inner().clone());
    let mut store = state
        .bookmarks
        .lock()
        .map_err(|_| MobiError::Internal("bookmark store lock poisoned".into()))?;
    store.delete_bookmark(&path, &hash, letter)?;
    Ok(store.list_bookmarks(&path, &hash))
}

#[tauri::command]
fn list_history(state: tauri::State<'_, AppState>) -> Vec<HistoryEntry> {
    state
        .history
        .lock()
        .map(|h| h.entries().to_vec())
        .unwrap_or_default()
}

#[tauri::command]
fn save_reading_position(
    state: tauri::State<'_, AppState>,
    position: ReadingPosition,
) -> Result<()> {
    let path = state
        .canonical_path
        .lock()
        .map(|p| p.clone())
        .unwrap_or_else(|p| p.into_inner().clone());
    let hash = state
        .content_hash
        .lock()
        .map(|h| h.clone())
        .unwrap_or_else(|h| h.into_inner().clone());
    let mut hist = state
        .history
        .lock()
        .map_err(|_| MobiError::Internal("history store lock poisoned".into()))?;
    hist.update_position(&path, Some(&hash), position)
}

#[tauri::command]
async fn switch_document(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    path: String,
    leaving_position: Option<ReadingPosition>,
) -> Result<SwitchDocumentPayload> {
    if let Some(pos) = leaving_position {
        let cur_path = state
            .canonical_path
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let cur_hash = state
            .content_hash
            .lock()
            .map(|h| h.clone())
            .unwrap_or_else(|h| h.into_inner().clone());
        if let Ok(mut hist) = state.history.lock() {
            let _ = hist.update_position(&cur_path, Some(&cur_hash), pos);
        }
    }

    let target = validate_pdf_path(&PathBuf::from(&path), None)?;
    let engine = state.engine.clone();
    let new_path = target.pdf_path.clone();

    let mut outcome = tauri::async_runtime::spawn_blocking(move || engine.switch_document(new_path))
        .await
        .map_err(|e| MobiError::Internal(format!("switch document task failed: {e}")))??;

    if let Ok(mut guard) = state.canonical_path.lock() {
        *guard = target.pdf_path.clone();
    }
    if let Ok(mut guard) = state.content_hash.lock() {
        *guard = outcome.metadata.content_hash.clone();
    }

    let bookmarks = if let Ok(mut store) = state.bookmarks.lock() {
        let _ = store.register_document(&target.pdf_path, &outcome.metadata.content_hash);
        store.list_bookmarks(&target.pdf_path, &outcome.metadata.content_hash)
    } else {
        Vec::new()
    };

    let (history, initial_position) = if let Ok(mut hist) = state.history.lock() {
        let _ = hist.record_open_with_hash(
            &target.pdf_path,
            outcome.metadata.title.clone(),
            Some(outcome.metadata.content_hash.clone()),
        );
        let pos = hist.get_position(&target.pdf_path, Some(&outcome.metadata.content_hash));
        (hist.entries().to_vec(), pos)
    } else {
        (Vec::new(), None)
    };

    let focus_page = initial_position
        .as_ref()
        .map(|p| p.page)
        .unwrap_or(0)
        .min(outcome.metadata.page_count.saturating_sub(1));
    let cached_hl = state.engine.cached_highlights_fast();
    let defer_highlights =
        cached_hl.is_none() && outcome.metadata.page_count > LAZY_SCAN_PAGE_THRESHOLD;
    let highlights = if let Some(h) = cached_hl {
        h
    } else if defer_highlights {
        Vec::new()
    } else {
        let eng = state.engine.clone();
        tauri::async_runtime::spawn_blocking(move || eng.list_highlights())
            .await
            .map_err(|e| MobiError::Internal(format!("list highlights failed: {e}")))??
    };

    spawn_deferred_document_scans(
        &app,
        &state.engine,
        &mut outcome.metadata,
        focus_page,
        defer_highlights,
    );

    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_title(&format!("mobi — {}", outcome.metadata.file_name));
    }

    start_pdf_watcher_for_path(&app, &state, target.pdf_path, state.engine.clone());

    Ok(SwitchDocumentPayload {
        metadata: outcome.metadata,
        outline: outcome.outline,
        initial_position,
        bookmarks,
        highlights,
        history,
    })
}

#[tauri::command]
fn toggle_fullscreen(app: tauri::AppHandle) -> Result<bool> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| MobiError::Internal("main window not found".into()))?;
    let currently_fs = win
        .is_fullscreen()
        .map_err(|e| MobiError::Internal(format!("failed to query fullscreen state: {e}")))?;
    let next = !currently_fs;
    win.set_fullscreen(next)
        .map_err(|e| MobiError::Internal(format!("failed to set fullscreen: {e}")))?;
    Ok(next)
}

#[tauri::command]
fn request_close(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    leaving_position: Option<ReadingPosition>,
) -> Result<()> {
    if let Some(pos) = leaving_position {
        let path = state
            .canonical_path
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let hash = state
            .content_hash
            .lock()
            .map(|h| h.clone())
            .unwrap_or_else(|h| h.into_inner().clone());
        if let Ok(mut hist) = state.history.lock() {
            let _ = hist.update_position(&path, Some(&hash), pos);
        }
    }
    if state.engine.has_unsaved_changes_sync() {
        let _ = app.emit("close-confirmation-requested", ());
    } else {
        state.force_closing.store(true, Ordering::SeqCst);
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.close();
        }
    }
    Ok(())
}

#[tauri::command]
async fn confirm_close_action(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    action: String,
    leaving_position: Option<ReadingPosition>,
) -> Result<()> {
    if let Some(pos) = leaving_position
        && (action == "save" || action == "discard")
    {
        let path = state
            .canonical_path
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|p| p.into_inner().clone());
        let hash = state
            .content_hash
            .lock()
            .map(|h| h.clone())
            .unwrap_or_else(|h| h.into_inner().clone());
        if let Ok(mut hist) = state.history.lock() {
            let _ = hist.update_position(&path, Some(&hash), pos);
        }
    }
    match action.as_str() {
        "save" => {
            let engine = state.engine.clone();
            tauri::async_runtime::spawn_blocking(move || engine.save_document())
                .await
                .map_err(|e| MobiError::Internal(format!("save task failed: {e}")))??;
            state.force_closing.store(true, Ordering::SeqCst);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.close();
            }
        }
        "discard" => {
            state.force_closing.store(true, Ordering::SeqCst);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.close();
            }
        }
        "cancel" => {}
        other => {
            return Err(MobiError::Internal(format!(
                "unknown close confirmation action '{other}'"
            )));
        }
    }
    Ok(())
}

/// Convert a browser `KeyboardEvent.key` or wheel token into a `KeyChord`.
pub fn normalize_dom_chord(ctrl: bool, alt: bool, shift: bool, raw_key: &str) -> Option<KeyChord> {
    match raw_key {
        "Control" | "Shift" | "Alt" | "Meta" | "CapsLock" | "Dead" | "Unidentified" => {
            return None;
        }
        _ => {}
    }

    let key = match raw_key {
        "ScrollUp" => KeyInput::ScrollUp,
        "ScrollDown" => KeyInput::ScrollDown,
        "PageUp" => KeyInput::PageUp,
        "PageDown" => KeyInput::PageDown,
        "ArrowUp" => KeyInput::ArrowUp,
        "ArrowDown" => KeyInput::ArrowDown,
        "ArrowLeft" => KeyInput::ArrowLeft,
        "ArrowRight" => KeyInput::ArrowRight,
        "Home" => KeyInput::Home,
        "End" => KeyInput::End,
        " " | "Space" => KeyInput::Space,
        "Tab" => KeyInput::Tab,
        "Enter" => KeyInput::Enter,
        "Escape" => KeyInput::Escape,
        "Backspace" => KeyInput::Backspace,
        "Delete" => KeyInput::Delete,
        other => {
            let mut chars = other.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let (norm_shift, norm_ch) = if ch.is_ascii_alphabetic() {
                let s = shift || ch.is_ascii_uppercase();
                let c = if s {
                    ch.to_ascii_uppercase()
                } else {
                    ch.to_ascii_lowercase()
                };
                (s, c)
            } else {
                (false, ch)
            };
            return Some(KeyChord {
                ctrl,
                alt,
                shift: norm_shift,
                key: KeyInput::Char(norm_ch),
            });
        }
    };

    Some(KeyChord {
        ctrl,
        alt,
        shift,
        key,
    })
}

/// Run the mobi desktop application.
pub fn run(launch: LaunchConfig) -> Result<()> {
    let mut notifier = StartupNotifier::from_raw_fd_opt(launch.startup_fd);
    let result = run_inner(launch, &mut notifier);
    if let Err(ref err) = result {
        notifier.signal_error(&err.to_string());
    }
    result
}

fn run_inner(launch: LaunchConfig, notifier: &mut StartupNotifier) -> Result<()> {
    let paths = AppPaths::resolve_and_ensure()?;
    let settings = AppSettings::load_or_default(&paths.settings_file);
    let disk_cache = Some(DiskCache::open(
        paths.cache_dir.clone(),
        settings.persistent_cache_enabled,
        settings.persistent_cache_max_documents,
        settings.persistent_cache_max_bytes,
    ));

    let engine = PdfEngine::open_with_options(
        &launch.pdf_path,
        settings.render_cache_pages,
        settings.render_cache_max_bytes,
        disk_cache,
    )?;
    let initial_meta = engine.metadata()?;

    let mut bookmarks = BookmarkStore::load_or_create(&paths.bookmarks_file)?;
    if !initial_meta.content_hash.is_empty() {
        bookmarks.register_document(&launch.pdf_path, &initial_meta.content_hash)?;
    }

    let mut history = HistoryStore::load_or_create(&paths.history_file)?;
    let initial_hash_opt = if initial_meta.content_hash.is_empty() {
        None
    } else {
        Some(initial_meta.content_hash.clone())
    };
    history.record_open_with_hash(
        &launch.pdf_path,
        initial_meta.title.clone(),
        initial_hash_opt,
    )?;

    let (keybinds, initial_keybind_report) = KeybindManager::load_or_init(&paths.keybinds_file)?;

    let file_name = initial_meta.file_name.clone();
    let pdf_path = launch.pdf_path.clone();
    let keybinds_path = paths.keybinds_file.clone();

    let app_state = AppState {
        engine: engine.clone(),
        canonical_path: Mutex::new(launch.pdf_path),
        content_hash: Mutex::new(initial_meta.content_hash),
        keybinds: keybinds.clone(),
        initial_keybind_report,
        dispatcher: Mutex::new(KeyDispatcher::default()),
        bookmarks: Mutex::new(bookmarks),
        history: Mutex::new(history),
        settings,
        has_explicit_page: launch.initial_page.is_some(),
        initial_page: launch.initial_page.unwrap_or(0),
        force_closing: AtomicBool::new(false),
        watchers: Mutex::new(None),
        pdf_watcher_stop: Mutex::new(None),
    };

    // Move notifier into Tauri setup so the launcher receives readiness only once
    // the desktop window has been constructed cleanly.
    let setup_notifier = std::sync::Arc::new(Mutex::new(Some(std::mem::replace(
        notifier,
        StartupNotifier::from_raw_fd_opt(None),
    ))));
    let setup_notifier_clone = std::sync::Arc::clone(&setup_notifier);

    tauri::Builder::default()
        .manage(app_state)
        .register_asynchronous_uri_scheme_protocol("mobipage", |ctx, request, responder| {
            let Some(req) = parse_mobipage_uri(request.uri().path(), request.uri().query())
            else {
                let resp = tauri::http::Response::builder()
                    .status(tauri::http::StatusCode::BAD_REQUEST)
                    .body(Vec::new())
                    .unwrap_or_default();
                responder.respond(resp);
                return;
            };
            let MobipageRequest {
                doc_gen,
                page_index,
                scale,
                width_pt,
                height_pt,
                tile,
                render_gen,
                priority,
                cached_only,
            } = req;

            let engine = ctx.app_handle().state::<AppState>().engine.clone();
            if cached_only {
                if let Some(bmp) = engine
                    .get_cached_bmp_only(doc_gen, page_index, scale, width_pt, height_pt)
                {
                    let bytes = Arc::unwrap_or_clone(bmp.bytes);
                    let resp = tauri::http::Response::builder()
                        .status(tauri::http::StatusCode::OK)
                        .header(tauri::http::header::CONTENT_TYPE, "image/bmp")
                        .header(tauri::http::header::CACHE_CONTROL, "no-store")
                        .body(bytes)
                        .unwrap_or_default();
                    responder.respond(resp);
                } else {
                    let resp = tauri::http::Response::builder()
                        .status(tauri::http::StatusCode::CONFLICT)
                        .body(Vec::new())
                        .unwrap_or_default();
                    responder.respond(resp);
                }
                return;
            }
            if priority == 0 && (doc_gen == 0 || doc_gen == engine.doc_generation()) {
                engine.set_render_focus(page_index, scale, render_gen);
            }
            engine.render_page_bmp_tile_async(
                doc_gen,
                page_index,
                scale,
                width_pt,
                height_pt,
                tile,
                render_gen,
                priority,
                move |res| match res {
                    Ok(bmp) => {
                        let bytes = Arc::unwrap_or_clone(bmp.bytes);
                        let resp = tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::OK)
                            .header(tauri::http::header::CONTENT_TYPE, "image/bmp")
                            .header(tauri::http::header::CACHE_CONTROL, "no-store")
                            .body(bytes)
                            .unwrap_or_default();
                        responder.respond(resp);
                    }
                    Err(err) => {
                        let status = if err.to_string().contains("stale") {
                            tauri::http::StatusCode::CONFLICT
                        } else {
                            tauri::http::StatusCode::INTERNAL_SERVER_ERROR
                        };
                        let resp = tauri::http::Response::builder()
                            .status(status)
                            .body(err.to_string().into_bytes())
                            .unwrap_or_default();
                        responder.respond(resp);
                    }
                },
            );
        })
        .setup(move |app| {
            let window_title = format!("mobi — {file_name}");
            let _window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("index.html".into()),
            )
            .title(window_title)
            .inner_size(1120.0, 860.0)
            .min_inner_size(520.0, 420.0)
            .incognito(true)
            .resizable(true)
            .build()?;

            let handles = WatcherHandles::new();
            let stop_flag = handles.stop_flag();

            let state = app.state::<AppState>();
            start_pdf_watcher_for_path(app.handle(), &state, pdf_path, engine.clone());

            let app_kb = app.handle().clone();
            if let Err(err) = spawn_keybind_watcher(
                keybinds_path,
                keybinds.clone(),
                stop_flag,
                move |report| {
                    let _ = app_kb.emit("keybinds-reloaded", report);
                },
            ) {
                log::warn!("Keybind watcher disabled: {err}");
            }

            if let Ok(mut guard) = state.watchers.lock() {
                *guard = Some(handles);
            }

            if let Ok(mut guard) = setup_notifier_clone.lock()
                && let Some(mut n) = guard.take()
            {
                n.signal_ready();
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if state.force_closing.load(Ordering::SeqCst) {
                    return;
                }
                if state.engine.has_unsaved_changes() {
                    api.prevent_close();
                    let _ = window.emit("close-confirmation-requested", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            init_viewer,
            report_frontend_error,
            bump_render_generation,
            set_render_focus,
            get_closest_cached_scale,
            render_page,
            get_page_text_layout,
            get_page_links,
            generate_link_hints,
            open_external_link,
            dispatch_key_event,
            add_highlight,
            list_highlights,
            remove_highlight,
            save_document,
            discard_changes,
            set_bookmark,
            jump_bookmark,
            list_bookmarks,
            delete_bookmark,
            list_history,
            save_reading_position,
            switch_document,
            toggle_fullscreen,
            request_close,
            confirm_close_action,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| MobiError::Internal(format!("Tauri runtime error: {e}")))?;

    Ok(())
}

struct MobipageRequest {
    doc_gen: u64,
    page_index: usize,
    scale: f64,
    width_pt: f64,
    height_pt: f64,
    tile: Option<TileRect>,
    render_gen: u64,
    priority: u8,
    cached_only: bool,
}

fn parse_mobipage_uri(path: &str, query: Option<&str>) -> Option<MobipageRequest> {
    // Full page: /p/<doc_gen>/<page_index>/<scale_micros>/<w_pt_milli>/<h_pt_milli>/<render_gen>/<priority>
    // Tile:      /t/<doc_gen>/<page_index>/<scale_micros>/<w_pt_milli>/<h_pt_milli>/<tx>/<ty>/<tw>/<th >/<render_gen>/<priority>
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let cached_only = query.is_some_and(|q| q.split('&').any(|kv| kv == "cached_only=1"));

    if parts.len() == 8 && parts[0] == "p" {
        let doc_gen = parts[1].parse::<u64>().ok()?;
        let page_index = parts[2].parse::<usize>().ok()?;
        let scale = (parts[3].parse::<u64>().ok()? as f64) / 1_000_000.0;
        let width_pt = (parts[4].parse::<u64>().ok()? as f64) / 1_000.0;
        let height_pt = (parts[5].parse::<u64>().ok()? as f64) / 1_000.0;
        let render_gen = parts[6].parse::<u64>().ok()?;
        let priority = parts[7].parse::<u8>().ok()?;
        return Some(MobipageRequest {
            doc_gen,
            page_index,
            scale,
            width_pt,
            height_pt,
            tile: None,
            render_gen,
            priority,
            cached_only,
        });
    }

    if parts.len() == 12 && parts[0] == "t" {
        let doc_gen = parts[1].parse::<u64>().ok()?;
        let page_index = parts[2].parse::<usize>().ok()?;
        let scale = (parts[3].parse::<u64>().ok()? as f64) / 1_000_000.0;
        let width_pt = (parts[4].parse::<u64>().ok()? as f64) / 1_000.0;
        let height_pt = (parts[5].parse::<u64>().ok()? as f64) / 1_000.0;
        let x_px = parts[6].parse::<u32>().ok()?;
        let y_px = parts[7].parse::<u32>().ok()?;
        let w_px = parts[8].parse::<u32>().ok()?;
        let h_px = parts[9].parse::<u32>().ok()?;
        let render_gen = parts[10].parse::<u64>().ok()?;
        let priority = parts[11].parse::<u8>().ok()?;
        return Some(MobipageRequest {
            doc_gen,
            page_index,
            scale,
            width_pt,
            height_pt,
            tile: Some(TileRect {
                x_px,
                y_px,
                w_px,
                h_px,
            }),
            render_gen,
            priority,
            cached_only,
        });
    }

    None
}

impl Drop for AppState {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.pdf_watcher_stop.lock()
            && let Some(flag) = guard.take()
        {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

fn start_pdf_watcher_for_path(
    app: &tauri::AppHandle,
    state: &AppState,
    pdf_path: PathBuf,
    engine: PdfEngine,
) {
    let new_stop = Arc::new(AtomicBool::new(false));
    if let Ok(mut guard) = state.pdf_watcher_stop.lock() {
        if let Some(prev) = guard.take() {
            prev.store(true, Ordering::SeqCst);
        }
        *guard = Some(Arc::clone(&new_stop));
    }

    let app_pdf = app.clone();
    let app_pdf_err = app.clone();
    if let Err(err) = spawn_pdf_watcher(
        pdf_path,
        engine.clone(),
        new_stop,
        move |outcome| {
            let st = app_pdf.state::<AppState>();
            if let Ok(mut guard) = st.content_hash.lock() {
                *guard = outcome.metadata.content_hash.clone();
            }
            if let Ok(mut store) = st.bookmarks.lock() {
                let path = st
                    .canonical_path
                    .lock()
                    .map(|p| p.clone())
                    .unwrap_or_else(|p| p.into_inner().clone());
                let _ = store.register_document(&path, &outcome.metadata.content_hash);
            }
            let needs_sizes = !outcome.metadata.sizes_exact && outcome.metadata.page_count > 0;
            let needs_hash = outcome.metadata.content_hash.is_empty();
            let title = outcome.metadata.title.clone();
            let reload_gen = outcome.metadata.generation;
            let _ = app_pdf.emit("pdf-reloaded", outcome);
            if needs_hash {
                spawn_deferred_hash_reconcile(&app_pdf, &engine, title);
            }
            if needs_sizes {
                let app_sizes = app_pdf.clone();
                let _ = engine.collect_all_page_sizes_async(0, move |doc_gen, page_sizes| {
                    if doc_gen == reload_gen {
                        let _ = app_sizes.emit(
                            "page-sizes-updated",
                            PageSizesUpdatePayload {
                                generation: doc_gen,
                                page_sizes,
                            },
                        );
                    }
                });
            }
        },
        move |msg| {
            let _ = app_pdf_err.emit("viewer-warning", msg);
        },
    ) {
        log::warn!("PDF watcher disabled: {err}");
    }
}
