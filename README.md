<p align="center">
  <img src="./icons/icon.png" alt="Project Banner" width="800">
</p>

<h1 align="center">Mobi</h1>

<p>
A lightweight, keyboard-driven desktop PDF viewer written in Rust. It uses **Tauri 2** with the system WebKitGTK WebView, `poppler-glib` through `poppler-rs`, and `cairo-rs` for PDF rendering and annotation/outline extraction. A minimal TypeScript frontend provides virtualized canvas display and pointer interaction.
</p>

## Table of Contents

| Section                                                       | Description                                             |
| ------------------------------------------------------------- | ------------------------------------------------------- |
| [Installation and Building](#installation-and-building)       | Prerequisites, build, install, and uninstall            |
| [Usage](#usage)                                               | Opening PDFs, CLI options, and terminal detachment      |
| [Features](#features)                                         | Viewer, navigation, annotations, links, and live reload |
| [Keybindings](#keybindings)                                   | Default keyboard shortcuts                              |
| [Configuration](#configuration)                               | Keybinding syntax, customization, and live reload       |
| [Architecture](#architecture)                                 | Project structure and core dependencies                 |
| [Development and Contribution](#development-and-contribution) | Build, test, format, and lint                           |

## Installation and Building

### Prerequisites

| Requirement      | Details                                                                                                       |
| ---------------- | ------------------------------------------------------------------------------------------------------------- |
| Rust toolchain   | Edition 2024; `rustc` >= 1.92 is required by `tauri` 2.13 and `poppler-rs` 0.26. Tested with `rustc 1.101.0`. |
| Frontend bundler | `bun`, used to bundle `frontend/src/main.ts` into `frontend/dist/app.js`.                                     |
| System libraries | Ubuntu / Debian packages listed below.                                                                        |

Install the system dependencies:

```bash
sudo apt update && sudo apt install -y \
  build-essential \
  pkg-config \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  libpoppler-glib-dev \
  librsvg2-dev \
  libssl-dev
```

### Build and Global Install

Bundle the frontend and install `mobi` globally into `~/.cargo/bin`:

```bash
./install.sh
```

Or run the steps manually:

```bash
bash scripts/build-frontend.sh
cargo install --path . --locked
```

Make sure `${CARGO_HOME:-$HOME/.cargo}/bin` is in your `PATH`. To expose the executable system-wide without modifying `PATH`, create a symlink:

```bash
sudo ln -sf "${CARGO_HOME:-$HOME/.cargo}/bin/mobi" /usr/local/bin/mobi
```

### Uninstalling

Remove the installed executable:

```bash
cargo uninstall mobi
```

Optionally remove configuration and bookmark data:

```bash
rm -rf ~/.config/mobi ~/.local/share/mobi
```

## Usage

Open a PDF from the terminal:

```bash
mobi resume.pdf
mobi ~/Documents/research.pdf
mobi ./reports/annual-report.pdf
mobi "my report with spaces.pdf"
mobi --page 5 thesis.pdf
```

### Command-line options

| Option              | Description                                                                                      |
| ------------------- | ------------------------------------------------------------------------------------------------ |
| `-p, --page <PAGE>` | 1-indexed initial page to open.                                                                  |
| `--foreground`      | Keep `mobi` attached to the launching terminal; useful for viewing `RUST_LOG=mobi=debug` output. |
| `-h, --help`        | Print help.                                                                                      |
| `-V, --version`     | Print version.                                                                                   |

### Launch and Detachment Behaviour

| Behaviour           | Details                                                                                                                                                                                                                                                                                                   |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Terminal detachment | Normally, `mobi` validates the CLI arguments and PDF header synchronously, spawns a detached session (`setsid`) with standard streams detached from the terminal, waits over a readiness pipe until the window initializes, and returns control to the shell. Closing the terminal does not close `mobi`. |
| Multiple documents  | Each `mobi <file.pdf>` invocation opens an independent standalone window, so multiple PDFs can be viewed side by side.                                                                                                                                                                                    |
| Startup errors      | Missing paths, directories, unreadable files, non-PDF files, or damaged PDFs are reported to `stderr` with a non-zero exit code before returning to the shell.                                                                                                                                            |

## Features

| Feature                      | Description                                                                                                                                                                                                                                                                                                |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Minimal interface            | Viewport-focused layout with a subtle bottom-right HUD (`page / total`, zoom percentage, unsaved indicator) and no toolbars.                                                                                                                                                                               |
| Document index sidebar       | Toggle with `t`. Shows embedded PDF outlines (`PDF Outline`) when available, or font-size/weight/layout-based automatic heading detection (`Auto Headings`) when the PDF has no outline.                                                                                                                   |
| Highlights sidebar           | Toggle with `Shift + y`. Lists PDF highlights with colour swatch, page number, text snippet, click-to-jump navigation, and individual highlight deletion (`×`).                                                                                                                                            |
| Bookmarks / Jumps sidebar    | Toggle with `Shift + m`. Lists positional bookmarks (letter, page number, saved scroll position and zoom), supports click-to-jump, and individual bookmark deletion (`×`).                                                                                                                                 |
| Independent sidebars         | The document index, highlights, and bookmarks sidebars maintain independent visibility states and can remain open simultaneously.                                                                                                                                                                          |
| Configurable keybindings     | Reads `~/.config/mobi/keybinds.conf` and hot-reloads changes without restarting. Invalid edits report an error toast and keep the previous valid keybindings active.                                                                                                                                       |
| Live PDF reload              | Watches the opened PDF's parent directory, including atomic rename-replace workflows from Typst and LaTeX. Verifies `%PDF-` / `%%EOF` completeness before reloading and preserves current page, scroll position, zoom/fit mode, colour inversion, and sidebar states.                                      |
| Optimized zooming            | Provides immediate GPU-scaled visual feedback on the existing canvas and text/link layers, double-buffered canvas replacement to prevent flicker, prioritized worker rendering with stale-generation cancellation, and a byte-bounded LRU page cache.                                                      |
| Fit to width / height        | `Shift + w` fits the document to the available viewport width; `Shift + h` fits it to the available viewport height. Both account for open sidebars and padding and recalculate on window resize, fullscreen toggle, or sidebar toggles.                                                                   |
| Fullscreen                   | `f` toggles native Tauri window fullscreen while preserving reading position and zoom/fit state.                                                                                                                                                                                                           |
| Colour inversion             | `i` inverts rendered PDF pages (`invert(1) hue-rotate(180deg)`) without altering application UI chrome.                                                                                                                                                                                                    |
| Persistent PDF highlights    | Select text with the mouse (using Poppler character layout boxes), then use `h + <colour>` to create real PDF `/Highlight` annotations. Save changes with `Ctrl + s`.                                                                                                                                      |
| Positional bookmarks         | `m + <letter>` stores the current page, scroll position, and zoom; `j + <letter>` jumps back to it. Bookmarks are stored per PDF in `~/.local/share/mobi/bookmarks.json`, indexed by canonical path and content SHA-256 so they can survive recompilation and file moves/renames.                          |
| Clickable PDF hyperlinks     | Detects PDF link annotations, including hyperlinked text and images. Shows a pointer cursor and `Open link` tooltip on hover, navigates internal destinations, and opens validated `http://`, `https://`, and `mailto:` URLs via `xdg-open`. Blocks `javascript:`, `file:`, `data:`, and `vbscript:` URIs. |
| Keyboard link-hint mode      | `Shift + l` highlights visible links and assigns deterministic alphabetic hints. Typing a hint opens its link; interruption cancels the mode.                                                                                                                                                              |
| Unsaved changes confirmation | Intercepts window close (`q` or the window close button) and shows a `Save / Discard / Cancel` dialog only when unsaved highlights exist.                                                                                                                                                                  |

## Keybindings

Default shortcuts are defined in `~/.config/mobi/keybinds.conf`.

### General

| Keybinding           | Action                                         |
| -------------------- | ---------------------------------------------- |
| `i`                  | Invert PDF colours.                            |
| `f`                  | Toggle fullscreen.                             |
| `+` / `=`            | Zoom in.                                       |
| `-`                  | Zoom out.                                      |
| `0`                  | Reset zoom to `100%`.                          |
| `Shift + w`          | Fit document to width.                         |
| `Shift + h`          | Fit document to height.                        |
| `Shift + y`          | Toggle Highlights sidebar.                     |
| `Shift + m`          | Toggle Bookmarks / Jumps sidebar.              |
| `Shift + l`          | Activate link-hint mode.                       |
| `Ctrl + Scroll Down` | Zoom in.                                       |
| `Ctrl + Scroll Up`   | Zoom out.                                      |
| `t`                  | Toggle document index sidebar.                 |
| `Ctrl + s`           | Save PDF highlights.                           |
| `q`                  | Quit; prompts if unsaved highlights exist.     |
| `Escape`             | Cancel active sequence / clear text selection. |

### Navigation

| Keybinding                | Action                              |
| ------------------------- | ----------------------------------- |
| `ArrowDown` / `ArrowUp`   | Smoothly scroll down / up.          |
| `Space` / `Shift + Space` | Scroll one page down / up.          |
| `PageDown` / `PageUp`     | Jump to next / previous page.       |
| `g g`                     | Jump to the top of the document.    |
| `Shift + G`               | Jump to the bottom of the document. |

### Highlighting

Select text with the mouse, then press the following sequence:

| Keybinding | Action                  |
| ---------- | ----------------------- |
| `h + y`    | Apply yellow highlight. |
| `h + r`    | Apply red highlight.    |
| `h + g`    | Apply green highlight.  |
| `h + o`    | Apply orange highlight. |
| `h + b`    | Apply blue highlight.   |

### Positional Bookmarks

| Keybinding     | Action                                                   |
| -------------- | -------------------------------------------------------- |
| `m + <letter>` | Set or replace a positional bookmark (`a`–`z`, `A`–`Z`). |
| `j + <letter>` | Jump to the saved bookmark for the current PDF.          |

### Link-Hint Mode Behaviour

When `Shift + l` is pressed:

| Behaviour             | Details                                                                                                                                                                                                                  |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Hint display          | Visible links in the viewport are highlighted and labelled with home-row-first alphabetic hints (`a`, `s`, `d`, `f`, …). Prefix-free two- or three-letter alphabetic codes are used when more than 26 links are visible. |
| Hint selection        | Assigned hint letters take priority over single-key application shortcuts.                                                                                                                                               |
| Open link             | Typing a complete hint opens the internal or external link and exits link-hint mode.                                                                                                                                     |
| Mouse movement        | Immediately cancels link-hint mode.                                                                                                                                                                                      |
| Invalid input         | Pressing an unassigned or non-alphabetic key (including `+`, `-`, `Escape`, or modifier chords) cancels the mode without executing the interrupting key's normal action.                                                 |
| Scrolling and zooming | Scrolling or zooming in/out cancels the mode.                                                                                                                                                                            |
| View changes          | Resizing the window, toggling a sidebar, toggling fullscreen, or reloading the PDF cancels the mode.                                                                                                                     |

## Configuration

Configuration files live in:

```bash
~/.config/mobi/
```

On first launch, `mobi` creates `~/.config/mobi/keybinds.conf` automatically if it is missing. Positional bookmarks are stored separately in `~/.local/share/mobi/bookmarks.json`.

### Syntax

```conf
<key-sequence> = <action> [arguments]
```

| Syntax element      | Description                                                                                                                                                                                               |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Comments            | `#` at the start of a line or preceded by whitespace.                                                                                                                                                     |
| Modifiers           | `Ctrl+` (`Control+`, `C+`), `Alt+` (`Meta+`, `A+`), and `Shift+` (`S+`). Alphabetic keys with `Shift+` (for example, `Shift+w` and `Shift+G`) are case-normalized and distinct from unshifted keys.       |
| Multi-key sequences | Space-separated triggers such as `h y`, `g g`, and `m <letter>`.                                                                                                                                          |
| Placeholders        | `<letter>` matches any ASCII alphabetic key (`a`–`z`, `A`–`Z`) and binds its character to `$letter`.                                                                                                      |
| Special keys        | `ScrollUp`, `ScrollDown`, `PageUp`, `PageDown`, `ArrowUp`, `ArrowDown`, `ArrowLeft`, `ArrowRight`, `Home`, `End`, `Space`, `Tab`, `Enter`, `Escape`, `Backspace`, `Delete`, `Plus`, `Minus`, and `Equal`. |

### Supported Actions

| Action                                         | Description                                       |
| ---------------------------------------------- | ------------------------------------------------- |
| `toggle_invert`                                | Toggle PDF colour inversion.                      |
| `toggle_fullscreen` (`fullscreen`)             | Toggle fullscreen.                                |
| `zoom_in` / `zoom_out` / `zoom_reset`          | Change or reset zoom.                             |
| `fit_width` / `fit_height`                     | Fit the document to the viewport width or height. |
| `activate_link_hints` (`link_hints`)           | Activate keyboard link-hint mode.                 |
| `toggle_sidebar`                               | Toggle the document index sidebar.                |
| `toggle_highlights_sidebar`                    | Toggle the Highlights sidebar.                    |
| `toggle_bookmarks_sidebar`                     | Toggle the Bookmarks / Jumps sidebar.             |
| `save_document` (`save`)                       | Save PDF highlights.                              |
| `quit` (`close`)                               | Close mobi.                                       |
| `cancel`                                       | Cancel the active sequence or mode.               |
| `scroll_down` / `scroll_up`                    | Scroll vertically.                                |
| `scroll_page_down` / `scroll_page_up`          | Scroll by a page.                                 |
| `page_next` / `page_prev`                      | Navigate between pages.                           |
| `goto_top` / `goto_bottom`                     | Navigate to the beginning or end of the document. |
| `highlight <yellow\|red\|green\|orange\|blue>` | Apply a highlight of the specified colour.        |
| `set_bookmark <letter\|$letter>`               | Save a positional bookmark.                       |
| `jump_bookmark <letter\|$letter>`              | Navigate to a saved positional bookmark.          |

### Live Reloading and Validation

Saving `~/.config/mobi/keybinds.conf` reloads bindings immediately without restarting `mobi`.

The parser validates syntax, action names, arguments, and prefix-versus-leaf collisions (for example, binding both `j` and `j <letter>`). If a reload contains errors or an incomplete write, `mobi` keeps the previous valid keymap and shows a diagnostic toast with the line number and error.

### Default `keybinds.conf`

```conf
# --- General ---
i = toggle_invert
f = toggle_fullscreen
+ = zoom_in
= = zoom_in
- = zoom_out
0 = zoom_reset
Shift+w = fit_width
Shift+h = fit_height
Shift+y = toggle_highlights_sidebar
Shift+m = toggle_bookmarks_sidebar
Shift+l = activate_link_hints
Ctrl+ScrollDown = zoom_in
Ctrl+ScrollUp = zoom_out
t = toggle_sidebar
Ctrl+s = save_document
q = quit
Escape = cancel

# --- Navigation ---
ArrowDown = scroll_down
ArrowUp = scroll_up
PageDown = page_next
PageUp = page_prev
Space = scroll_page_down
Shift+Space = scroll_page_up
g g = goto_top
Shift+G = goto_bottom

# --- Highlighting (select text first, then h + colour) ---
h y = highlight yellow
h r = highlight red
h g = highlight green
h o = highlight orange
h b = highlight blue

# --- Positional Bookmarks (per-document) ---
m <letter> = set_bookmark $letter
j <letter> = jump_bookmark $letter
```

## Architecture

```text
mobi/
├── Cargo.toml
├── build.rs
├── tauri.conf.json
├── capabilities/default.json
├── icons/icon.png
├── scripts/build-frontend.sh
├── install.sh
├── src/
│   ├── main.rs                 # CLI entrypoint and detached launch handoff
│   ├── lib.rs                  # Library root for binary and integration tests
│   ├── cli.rs                  # Clap parsing, tilde expansion, %PDF- validation
│   ├── detach.rs               # setsid() detachment, FD_CLOEXEC readiness pipe
│   ├── error.rs                # Typed MobiError enum
│   ├── app.rs                  # Tauri state, IPC commands, close confirmation guard
│   ├── config/
│   │   ├── mod.rs
│   │   └── settings.rs         # XDG paths and cache/zoom defaults
│   ├── pdf/
│   │   ├── mod.rs
│   │   ├── document.rs         # Dedicated Poppler worker, priority queue, LRU cache
│   │   ├── renderer.rs         # Cairo ARgb32 -> packed RGBA conversion
│   │   ├── outline.rs          # Native PDF outline + font/layout heading fallback
│   │   └── annotations.rs      # Word span extraction and persistent /Highlight writes
│   ├── keybinds/
│   │   ├── mod.rs
│   │   ├── config.rs           # keybinds.conf loader, live reload, fast-path export
│   │   ├── parser.rs           # Key sequence lexer and conflict validator
│   │   └── dispatcher.rs       # Stateful multi-key sequence matcher
│   ├── bookmarks/
│   │   ├── mod.rs
│   │   └── storage.rs          # Per-PDF bookmarks indexed by path + content SHA-256
│   ├── links/
│   │   ├── mod.rs
│   │   ├── detection.rs        # PDF /Link annotation extraction and coordinate mapping
│   │   ├── navigation.rs       # URI scheme allowlist and xdg-open launcher
│   │   └── hints.rs            # Prefix-free alphabetic hint generator and state machine
│   └── watcher/
│       ├── mod.rs
│       └── reload.rs           # Debounced parent-dir watchers for PDF and keybinds
├── frontend/
│   ├── index.html
│   ├── styles/main.css
│   ├── src/main.ts             # Virtualized viewport, GPU zoom, link/hint overlays
│   └── dist/                   # Bundled static assets embedded by Tauri
├── docs/architecture.md
└── tests/
    ├── bookmarks_tests.rs
    ├── cli_tests.rs
    ├── keybinds_tests.rs
    ├── links_tests.rs
    └── pdf_and_watcher_tests.rs
```

### Core Dependencies

| Area                                 | Dependencies / Technologies                               |
| ------------------------------------ | --------------------------------------------------------- |
| Desktop runtime                      | `tauri` 2 (`webkit2gtk-4.1`, `gtk+-3.0`)                  |
| PDF rendering                        | `poppler-rs` (`0.26`, `v26_1`), `cairo-rs`, `glib`        |
| File watching                        | `notify`, `notify-debouncer-mini`                         |
| CLI and serialization                | `clap`, `serde`, `serde_json`, `thiserror`                |
| Caching, hashing, and OS integration | `lru`, `sha2`, `url`, `dirs`, `libc`, `log`, `env_logger` |

See [`docs/architecture.md`](docs/architecture.md) for deeper design notes.

## Development and Contribution

### Build Commands

```bash
# Bundle frontend TypeScript
bash scripts/build-frontend.sh

# Debug build
cargo build

# Release build
cargo build --release --locked
```

### Running Tests, Formatting, and Linting

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```
