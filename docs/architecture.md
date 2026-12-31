# mobi Architecture

## Overview

`mobi` keeps PDF rendering, text/outline analysis, keybinding state, bookmark persistence, and filesystem watching in Rust, while keeping the WebView frontend thin and focused on virtualized canvas presentation, mouse text selection, and smooth scrolling.

```text
src/
├── main.rs                 # CLI entry point (validates args/PDF before starting GUI)
├── lib.rs                  # Crate library exports for binary and integration tests
├── cli.rs                  # Clap argument parsing, tilde expansion, %PDF- header check
├── error.rs                # Typed MobiError enum with Tauri serialization
├── app.rs                  # Tauri AppState, async IPC commands, WindowEvent::CloseRequested guard
├── config/
│   ├── mod.rs
│   └── settings.rs         # XDG config/data directory resolution and viewer defaults
├── pdf/
│   ├── mod.rs
│   ├── document.rs         # PdfEngine actor thread, LRU RenderCache, atomic save, %PDF-/%%EOF check
│   ├── renderer.rs         # Poppler -> Cairo ARgb32 -> packed [w, h, RGBA] buffer
│   ├── outline.rs          # Native PopplerIndexIter extraction + font/layout heading fallback
│   └── annotations.rs      # Word-span text layout extraction + PopplerAnnotTextMarkup creation
├── keybinds/
│   ├── mod.rs
│   ├── config.rs           # KeybindManager (auto-init ~/.config/mobi/keybinds.conf, atomic swap)
│   ├── parser.rs           # Lexer/validator for single keys, chords, sequences, <letter> wildcards
│   └── dispatcher.rs       # Stateful KeyDispatcher with timeout and Escape cancellation
├── bookmarks/
│   ├── mod.rs
│   └── storage.rs          # Per-PDF positional bookmarks indexed by canonical path + content SHA-256
└── watcher/
    ├── mod.rs
    └── reload.rs           # Parent-dir inotify watchers with debounce and atomic-rename handling
```

## Key Engineering Decisions

### 1. PDF Engine: `poppler-glib` (`poppler-rs` + `cairo-rs`)
Poppler provides accurate typography for LaTeX, Typst, and general PDFs, native Cairo rasterization, per-character layout bounding boxes (`poppler_page_get_text_layout`), font metadata (`poppler_page_get_text_attributes`), outline extraction (`poppler_index_iter_*`), and writable `/Highlight` annotations (`poppler_annot_text_markup_new_highlight` + `poppler_document_save`).

### 2. Dedicated Single-Threaded PDF Worker (`PdfEngine`)
Poppler and GLib objects are not `Send`/`Sync`. `PdfEngine` confines the `poppler::Document` instance to a dedicated `mobi-pdf-worker` thread, exposing a thread-safe channel handle invoked from Tauri `async` commands via `tokio::task::spawn_blocking`. An `Arc<Mutex<LruCache<RenderCacheKey, Arc<RenderedPage>>>>` allows cache hits to return immediately without blocking on rendering, while zoom changes bump a `render_generation` counter so queued stale renders cancel immediately.

### 3. Zero-Encode RGBA IPC Transfer
Instead of PNG encoding on the backend and PNG decoding in WebKit, `render_page` packs `[u32 width_le, u32 height_le, RGBA...]` bytes and returns `tauri::ipc::Response`, which WebKit receives as a raw `ArrayBuffer` and blits directly into `<canvas>` via `ImageData`.

### 4. Native Outline vs. Automatic Heading Detection
`extract_outline` first inspects `poppler_index_iter_new` (explicitly handling `NULL` when no outline exists). Only if empty does it run `detect_headings`, which computes a character-weighted font-size histogram to identify body text size, filters repeating edge headers/footers and page numbers, promotes lines by size ratio, bold font weight, and structural prefixes (`1.2`, `Chapter`, etc.), and nests up to 4 levels. `OutlineSource::PdfOutline` and `OutlineSource::AutoDetected` are kept distinct across Rust and the UI.

### 5. Coordinate Mapping for Persistent Highlights
`poppler_page_get_text_layout` returns top-down coordinates, whereas PDF annotations (`PopplerRectangle` and `PopplerQuadrilateral`) use bottom-up PDF user space. `annotations.rs` flips `y` around `page_height` when constructing `PopplerQuadrilateral` entries, embeds selected text in the annotation contents, and renders changes immediately by invalidating only that page's cache entries.

### 6. Live Reload Reliability
Both PDF and `keybinds.conf` watchers attach to the **parent directory** via `notify-debouncer-mini` so atomic save-and-rename workflows (`typst`, `latexmk`, `vim`, `mv`) are reliably detected after inode replacement. Before reloading a PDF, the watcher checks `%PDF-` header and `%%EOF` trailer readiness with bounded retries, suppresses self-triggered writes during `save_document()`, and preserves reading position, zoom, colour inversion, and sidebar state.

### 7. Bookmark Identity Across Recompiles and Renames
Bookmarks are keyed in `~/.local/share/mobi/bookmarks.json` by both `canonical_path` and `content_sha256`. Lookup prefers `canonical_path` (surviving recompiles where content hash changes) and falls back to `content_sha256` (surviving renames or moves where content stays identical, migrating the stored path automatically).
