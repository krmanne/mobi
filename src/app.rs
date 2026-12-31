use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use crate::bookmarks::{BookmarkEntryDto, BookmarkPosition, BookmarkStore};
use crate::cli::LaunchConfig;
use crate::config::{AppPaths, AppSettings};
use crate::detach::StartupNotifier;
use crate::error::{MobiError, Result};
use crate::keybinds::{
    DispatchResult, HighlightColor, KeyChord, KeyDispatcher, KeyInput, KeybindManager,
    KeybindReloadReport,
};
use crate::links::{PageLinksDto, generate_hint_labels, open_external_url};
use crate::pdf::annotations::{HighlightDto, TopDownRect};
use crate::pdf::{DocumentMetadata, DocumentOutline, PageTextLayout, PdfEngine, ReloadOutcome};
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
    pub initial_page: usize,
    pub bookmarks: Vec<BookmarkEntryDto>,
    pub highlights: Vec<HighlightDto>,
    pub keybind_report: KeybindReloadReport,
    pub settings: ViewerSettingsDto,
}

pub struct AppState {
    pub engine: PdfEngine,
    pub canonical_path: Mutex<PathBuf>,
    pub content_hash: Mutex<String>,
    pub keybinds: KeybindManager,
    pub initial_keybind_report: KeybindReloadReport,
    pub dispatcher: Mutex<KeyDispatcher>,
    pub bookmarks: Mutex<BookmarkStore>,
    pub settings: AppSettings,
    pub initial_page: usize,
    pub force_closing: AtomicBool,
    pub watchers: Mutex<Option<WatcherHandles>>,
}

#[tauri::command]
fn report_frontend_error(message: String) {
    log::error!("frontend: {message}");
}

#[tauri::command]
fn init_viewer(state: tauri::State<'_, AppState>) -> Result<InitialViewerPayload> {
    let metadata = state.engine.metadata()?;
    let outline = state.engine.outline()?;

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
    let highlights = state.engine.list_highlights()?;

    Ok(InitialViewerPayload {
        metadata,
        outline,
        initial_page,
        bookmarks,
        highlights,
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

    log::debug!(
        "rendered page {} ({}x{}, {} bytes, gen={})",
        page_index,
        rendered.width,
        rendered.height,
        rendered.packed_rgba.len(),
        render_gen
    );

    Ok(tauri::ipc::Response::new(
        rendered.packed_rgba.as_ref().clone(),
    ))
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
fn request_close(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<()> {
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
) -> Result<()> {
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
    let settings = AppSettings::default();
    let paths = AppPaths::resolve_and_ensure()?;

    let engine = PdfEngine::open_with_budget(
        &launch.pdf_path,
        settings.render_cache_pages,
        settings.render_cache_max_bytes,
    )?;
    let initial_meta = engine.metadata()?;

    let mut bookmarks = BookmarkStore::load_or_create(&paths.bookmarks_file)?;
    bookmarks.register_document(&launch.pdf_path, &initial_meta.content_hash)?;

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
        settings,
        initial_page: launch.initial_page.unwrap_or(0),
        force_closing: AtomicBool::new(false),
        watchers: Mutex::new(None),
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

            let app_pdf = app.handle().clone();
            let app_pdf_err = app.handle().clone();
            if let Err(err) = spawn_pdf_watcher(
                pdf_path,
                engine.clone(),
                stop_flag.clone(),
                move |outcome| {
                    let state = app_pdf.state::<AppState>();
                    if let Ok(mut guard) = state.content_hash.lock() {
                        *guard = outcome.metadata.content_hash.clone();
                    }
                    if let Ok(mut store) = state.bookmarks.lock() {
                        let path = state
                            .canonical_path
                            .lock()
                            .map(|p| p.clone())
                            .unwrap_or_else(|p| p.into_inner().clone());
                        let _ = store.register_document(&path, &outcome.metadata.content_hash);
                    }
                    let _ = app_pdf.emit("pdf-reloaded", outcome);
                },
                move |msg| {
                    let _ = app_pdf_err.emit("viewer-warning", msg);
                },
            ) {
                log::warn!("PDF watcher disabled: {err}");
            }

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

            let state = app.state::<AppState>();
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
            toggle_fullscreen,
            request_close,
            confirm_close_action,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| MobiError::Internal(format!("Tauri runtime error: {e}")))?;

    Ok(())
}
