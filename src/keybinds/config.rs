use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::error::{MobiError, Result};
use crate::keybinds::dispatcher::ResolvedAction;
use crate::keybinds::parser::{Action, BookmarkSlot, KeyInput, KeyTrigger, Keymap, parse_keybinds};

/// Default keybinding configuration written to `~/.config/mobi/keybinds.conf` on first run.
pub const DEFAULT_KEYBINDS_CONF: &str = r#"# mobi keybinding configuration
# Changes to this file are detected and reloaded automatically.
#
# Syntax:
#   <key-sequence> = <action> [arguments]
#
# Modifiers:
#   Ctrl+, Alt+, Shift+
#
# Multi-key sequences:
#   Space-separated keys, e.g. `h y`, `g g`, `m <letter>`, `j <letter>`
#
# Placeholders:
#   <letter> matches any alphabetic key (a-z, A-Z) and can be passed as $letter.
#
# Special keys:
#   ScrollUp, ScrollDown, PageUp, PageDown, ArrowUp, ArrowDown,
#   ArrowLeft, ArrowRight, Home, End, Space, Tab, Enter, Escape

# --- General ---
i = toggle_invert
f = toggle_fullscreen
+ = zoom_in
= = zoom_in
- = zoom_out
0 = zoom_reset
Shift+w = fit_width
Shift+h = toggle_highlights_sidebar
Shift+m = toggle_bookmarks_sidebar
Shift+o = toggle_history_sidebar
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
"#;

/// Pre-resolved single-step binding shipped to the frontend for zero-IPC-wait dispatch.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SingleBindingDto {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
    pub action: ResolvedAction,
}

/// Outcome of loading or reloading `keybinds.conf`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct KeybindReloadReport {
    pub ok: bool,
    pub path: String,
    pub rule_count: usize,
    pub error: Option<String>,
    pub single_bindings: Vec<SingleBindingDto>,
}

/// Thread-safe live keymap holder that retains the last valid config on error.
#[derive(Debug, Clone)]
pub struct KeybindManager {
    path: PathBuf,
    keymap: Arc<RwLock<Keymap>>,
}

impl KeybindManager {
    /// Ensure the config file exists (writing defaults if absent) and load it.
    /// If an existing file has syntax/validation errors, falls back to built-in defaults
    /// and returns the parse warning in the report instead of crashing.
    pub fn load_or_init(path: &Path) -> Result<(Self, KeybindReloadReport)> {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|source| MobiError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            std::fs::write(path, DEFAULT_KEYBINDS_CONF).map_err(|source| MobiError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }

        let default_keymap = parse_keybinds(DEFAULT_KEYBINDS_CONF)?;
        let content = std::fs::read_to_string(path).map_err(|source| MobiError::Io {
            path: path.to_path_buf(),
            source,
        })?;

        match parse_keybinds(&content) {
            Ok(parsed) => {
                let count = parsed.rules().len();
                let single_bindings = extract_single_bindings(&parsed);
                let manager = Self {
                    path: path.to_path_buf(),
                    keymap: Arc::new(RwLock::new(parsed)),
                };
                let report = KeybindReloadReport {
                    ok: true,
                    path: path.display().to_string(),
                    rule_count: count,
                    error: None,
                    single_bindings,
                };
                Ok((manager, report))
            }
            Err(err) => {
                let count = default_keymap.rules().len();
                let single_bindings = extract_single_bindings(&default_keymap);
                let manager = Self {
                    path: path.to_path_buf(),
                    keymap: Arc::new(RwLock::new(default_keymap)),
                };
                let report = KeybindReloadReport {
                    ok: false,
                    path: path.display().to_string(),
                    rule_count: count,
                    error: Some(err.to_string()),
                    single_bindings,
                };
                Ok((manager, report))
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn snapshot(&self) -> Keymap {
        self.keymap
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    pub fn single_bindings(&self) -> Vec<SingleBindingDto> {
        extract_single_bindings(&self.snapshot())
    }

    /// Re-read and validate `keybinds.conf`, atomically replacing the active keymap
    /// only when parsing succeeds. Retains the last valid keymap on any error.
    pub fn reload_from_disk(&self) -> KeybindReloadReport {
        let current = self.snapshot();
        let content = match std::fs::read_to_string(&self.path) {
            Ok(c) => c,
            Err(err) => {
                return KeybindReloadReport {
                    ok: false,
                    path: self.path.display().to_string(),
                    rule_count: current.rules().len(),
                    error: Some(format!("failed to read {}: {err}", self.path.display())),
                    single_bindings: extract_single_bindings(&current),
                };
            }
        };

        // Ignore empty transient writes while editors truncate and rewrite.
        if content.trim().is_empty() {
            return KeybindReloadReport {
                ok: false,
                path: self.path.display().to_string(),
                rule_count: current.rules().len(),
                error: Some("keybinds.conf is empty; keeping previous keybindings".into()),
                single_bindings: extract_single_bindings(&current),
            };
        }

        match parse_keybinds(&content) {
            Ok(new_map) => {
                let count = new_map.rules().len();
                let single_bindings = extract_single_bindings(&new_map);
                if let Ok(mut guard) = self.keymap.write() {
                    *guard = new_map;
                }
                KeybindReloadReport {
                    ok: true,
                    path: self.path.display().to_string(),
                    rule_count: count,
                    error: None,
                    single_bindings,
                }
            }
            Err(err) => KeybindReloadReport {
                ok: false,
                path: self.path.display().to_string(),
                rule_count: current.rules().len(),
                error: Some(err.to_string()),
                single_bindings: extract_single_bindings(&current),
            },
        }
    }
}

fn extract_single_bindings(keymap: &Keymap) -> Vec<SingleBindingDto> {
    let mut out = Vec::new();
    for rule in keymap.rules() {
        if rule.sequence.len() != 1 {
            continue;
        }
        let KeyTrigger::Exact(chord) = &rule.sequence[0] else {
            continue;
        };
        let Some(action) = resolve_static_action(&rule.action) else {
            continue;
        };
        let key = match &chord.key {
            KeyInput::Char(c) => c.to_string(),
            other => other.to_string(),
        };
        out.push(SingleBindingDto {
            ctrl: chord.ctrl,
            alt: chord.alt,
            shift: chord.shift,
            key,
            action,
        });
    }
    out
}

fn resolve_static_action(action: &Action) -> Option<ResolvedAction> {
    Some(match action {
        Action::ToggleInvert => ResolvedAction::ToggleInvert,
        Action::ToggleFullscreen => ResolvedAction::ToggleFullscreen,
        Action::ZoomIn => ResolvedAction::ZoomIn,
        Action::ZoomOut => ResolvedAction::ZoomOut,
        Action::ZoomReset => ResolvedAction::ZoomReset,
        Action::FitWidth => ResolvedAction::FitWidth,
        Action::FitHeight => ResolvedAction::FitHeight,
        Action::ActivateLinkHints => ResolvedAction::ActivateLinkHints,
        Action::ToggleSidebar => ResolvedAction::ToggleSidebar,
        Action::ToggleHighlightsSidebar => ResolvedAction::ToggleHighlightsSidebar,
        Action::ToggleBookmarksSidebar => ResolvedAction::ToggleBookmarksSidebar,
        Action::ToggleHistorySidebar => ResolvedAction::ToggleHistorySidebar,
        Action::SaveDocument => ResolvedAction::SaveDocument,
        Action::Quit => ResolvedAction::Quit,
        Action::Cancel => ResolvedAction::Cancel,
        Action::ScrollDown => ResolvedAction::ScrollDown,
        Action::ScrollUp => ResolvedAction::ScrollUp,
        Action::ScrollPageDown => ResolvedAction::ScrollPageDown,
        Action::ScrollPageUp => ResolvedAction::ScrollPageUp,
        Action::PageNext => ResolvedAction::PageNext,
        Action::PagePrev => ResolvedAction::PagePrev,
        Action::GotoTop => ResolvedAction::GotoTop,
        Action::GotoBottom => ResolvedAction::GotoBottom,
        Action::Highlight(c) => ResolvedAction::Highlight(*c),
        Action::SetBookmark(BookmarkSlot::Fixed(c)) => ResolvedAction::SetBookmark(*c),
        Action::JumpBookmark(BookmarkSlot::Fixed(c)) => ResolvedAction::JumpBookmark(*c),
        Action::SetBookmark(BookmarkSlot::CapturedLetter)
        | Action::JumpBookmark(BookmarkSlot::CapturedLetter) => return None,
    })
}
