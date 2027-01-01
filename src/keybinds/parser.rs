use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{MobiError, Result};

/// Supported PDF highlight colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HighlightColor {
    Yellow,
    Red,
    Green,
    Orange,
    Blue,
}

impl HighlightColor {
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "yellow" | "y" => Some(Self::Yellow),
            "red" | "r" => Some(Self::Red),
            "green" | "g" => Some(Self::Green),
            "orange" | "o" => Some(Self::Orange),
            "blue" | "b" => Some(Self::Blue),
            _ => None,
        }
    }

    /// RGB 0.0..=1.0 values for PDF annotation color.
    pub fn rgb_f64(self) -> (f64, f64, f64) {
        match self {
            Self::Yellow => (1.0, 0.92, 0.23),
            Self::Red => (0.96, 0.36, 0.36),
            Self::Green => (0.42, 0.85, 0.45),
            Self::Orange => (1.0, 0.64, 0.18),
            Self::Blue => (0.38, 0.68, 0.98),
        }
    }
}

/// Target slot for bookmark set/jump actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BookmarkSlot {
    Fixed(char),
    CapturedLetter,
}

/// Configurable viewer action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "arg", rename_all = "snake_case")]
pub enum Action {
    ToggleInvert,
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FitWidth,
    FitHeight,
    ActivateLinkHints,
    ToggleSidebar,
    ToggleHighlightsSidebar,
    ToggleBookmarksSidebar,
    ToggleHistorySidebar,
    SaveDocument,
    Quit,
    Cancel,
    ScrollDown,
    ScrollUp,
    ScrollPageDown,
    ScrollPageUp,
    PageNext,
    PagePrev,
    GotoTop,
    GotoBottom,
    Highlight(HighlightColor),
    SetBookmark(BookmarkSlot),
    JumpBookmark(BookmarkSlot),
}

/// Discrete key or mouse-wheel input token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyInput {
    Char(char),
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    Space,
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
}

impl fmt::Display for KeyInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(c) => write!(f, "{c}"),
            Self::ScrollUp => write!(f, "ScrollUp"),
            Self::ScrollDown => write!(f, "ScrollDown"),
            Self::PageUp => write!(f, "PageUp"),
            Self::PageDown => write!(f, "PageDown"),
            Self::ArrowUp => write!(f, "ArrowUp"),
            Self::ArrowDown => write!(f, "ArrowDown"),
            Self::ArrowLeft => write!(f, "ArrowLeft"),
            Self::ArrowRight => write!(f, "ArrowRight"),
            Self::Home => write!(f, "Home"),
            Self::End => write!(f, "End"),
            Self::Space => write!(f, "Space"),
            Self::Tab => write!(f, "Tab"),
            Self::Enter => write!(f, "Enter"),
            Self::Escape => write!(f, "Escape"),
            Self::Backspace => write!(f, "Backspace"),
            Self::Delete => write!(f, "Delete"),
        }
    }
}

/// A single key/wheel event with modifier flags.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: KeyInput,
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            write!(f, "Ctrl+")?;
        }
        if self.alt {
            write!(f, "Alt+")?;
        }
        if self.shift {
            write!(f, "Shift+")?;
        }
        write!(f, "{}", self.key)
    }
}

/// One step in a key sequence: either an exact chord or an alphabetic `<letter>` wildcard.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyTrigger {
    Exact(KeyChord),
    LetterPlaceholder { ctrl: bool, alt: bool },
}

impl KeyTrigger {
    /// Returns captured letter if this trigger matches `chord`.
    pub fn matches(&self, chord: &KeyChord) -> Option<Option<char>> {
        match self {
            Self::Exact(expected) => {
                if expected == chord {
                    Some(None)
                } else {
                    None
                }
            }
            Self::LetterPlaceholder { ctrl, alt } => {
                if *ctrl == chord.ctrl
                    && *alt == chord.alt
                    && let KeyInput::Char(c) = chord.key
                    && c.is_ascii_alphabetic()
                {
                    return Some(Some(c));
                }
                None
            }
        }
    }

    pub fn is_placeholder(&self) -> bool {
        matches!(self, Self::LetterPlaceholder { .. })
    }
}

impl fmt::Display for KeyTrigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(c) => write!(f, "{c}"),
            Self::LetterPlaceholder { ctrl, alt } => {
                if *ctrl {
                    write!(f, "Ctrl+")?;
                }
                if *alt {
                    write!(f, "Alt+")?;
                }
                write!(f, "<letter>")
            }
        }
    }
}

pub type KeySequence = Vec<KeyTrigger>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingRule {
    pub line: usize,
    pub sequence: KeySequence,
    pub action: Action,
}

/// Validated collection of keybinding rules.
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    rules: Vec<KeyBindingRule>,
}

impl Keymap {
    pub fn new(rules: Vec<KeyBindingRule>) -> Self {
        Self { rules }
    }

    pub fn rules(&self) -> &[KeyBindingRule] {
        &self.rules
    }
}

/// Parse and validate `keybinds.conf` contents.
pub fn parse_keybinds(input: &str) -> Result<Keymap> {
    let mut rules = Vec::new();

    for (idx, raw_line) in input.lines().enumerate() {
        let line_num = idx + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        let (lhs, rhs) = split_keybind_assignment(line, line_num)?;

        let lhs = lhs.trim();
        let rhs = rhs.trim();
        if lhs.is_empty() {
            return Err(MobiError::KeybindConfig(format!(
                "line {line_num}: missing key sequence before '='"
            )));
        }
        if rhs.is_empty() {
            return Err(MobiError::KeybindConfig(format!(
                "line {line_num}: missing action after '='"
            )));
        }

        let sequence = parse_sequence(lhs, line_num)?;
        let has_placeholder = sequence.iter().any(|t| t.is_placeholder());
        let action = parse_action(rhs, has_placeholder, line_num)?;

        rules.push(KeyBindingRule {
            line: line_num,
            sequence,
            action,
        });
    }

    validate_conflicts(&rules)?;
    Ok(Keymap::new(rules))
}

/// Split `<keys> = <action>` while allowing `=` or `Ctrl+=` as a key token on the LHS.
fn split_keybind_assignment(line: &str, line_num: usize) -> Result<(&str, &str)> {
    if let Some(idx) = line.find(" = ") {
        return Ok((&line[..idx], &line[idx + 3..]));
    }
    if let Some(rest) = line.strip_prefix('=') {
        let trimmed = rest.trim_start();
        if let Some(rhs) = trimmed.strip_prefix('=') {
            return Ok(("=", rhs));
        }
    }
    line.split_once('=').ok_or_else(|| {
        MobiError::KeybindConfig(format!("line {line_num}: expected '<keys> = <action>'"))
    })
}

fn strip_comment(line: &str) -> &str {
    // Allow `#` as a key token if escaped or standalone, otherwise treat `#` after whitespace/start as comment.
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &line[..i];
        }
    }
    line
}

fn parse_sequence(lhs: &str, line_num: usize) -> Result<KeySequence> {
    let mut seq = Vec::new();
    for token in lhs.split_whitespace() {
        seq.push(parse_trigger(token, line_num)?);
    }
    if seq.is_empty() {
        return Err(MobiError::KeybindConfig(format!(
            "line {line_num}: empty key sequence"
        )));
    }
    Ok(seq)
}

fn parse_trigger(token: &str, line_num: usize) -> Result<KeyTrigger> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;

    // Handle trailing literal `+` (e.g. `+` or `Ctrl++`).
    let (mods_part, key_part) = if token == "+" {
        ("", "+")
    } else if let Some(prefix) = token.strip_suffix("++") {
        (prefix, "+")
    } else if let Some((prefix, last)) = token.rsplit_once('+') {
        (prefix, last)
    } else {
        ("", token)
    };

    if !mods_part.is_empty() {
        for m in mods_part.split('+') {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "c" => ctrl = true,
                "alt" | "meta" | "a" => alt = true,
                "shift" | "s" => shift = true,
                other => {
                    return Err(MobiError::KeybindConfig(format!(
                        "line {line_num}: unknown modifier '{other}' in '{token}'"
                    )));
                }
            }
        }
    }

    if key_part.eq_ignore_ascii_case("<letter>") {
        if shift {
            return Err(MobiError::KeybindConfig(format!(
                "line {line_num}: Shift+ cannot be combined with <letter> (it matches a-z and A-Z)"
            )));
        }
        return Ok(KeyTrigger::LetterPlaceholder { ctrl, alt });
    }

    let key = parse_key_input(key_part, &mut shift, line_num)?;
    Ok(KeyTrigger::Exact(KeyChord {
        ctrl,
        alt,
        shift,
        key,
    }))
}

fn parse_key_input(key_part: &str, shift: &mut bool, line_num: usize) -> Result<KeyInput> {
    let mut chars = key_part.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            if c.is_ascii_uppercase() {
                *shift = true;
            }
            let normalized = if *shift {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            };
            return Ok(KeyInput::Char(normalized));
        }
        return Ok(KeyInput::Char(c));
    }

    match key_part.to_ascii_lowercase().as_str() {
        "plus" => Ok(KeyInput::Char('+')),
        "minus" => Ok(KeyInput::Char('-')),
        "equal" | "equals" => Ok(KeyInput::Char('=')),
        "scrollup" | "scroll_up" | "wheelup" => Ok(KeyInput::ScrollUp),
        "scrolldown" | "scroll_down" | "wheeldown" => Ok(KeyInput::ScrollDown),
        "pageup" | "page_up" | "pgup" => Ok(KeyInput::PageUp),
        "pagedown" | "page_down" | "pgdown" => Ok(KeyInput::PageDown),
        "arrowup" | "up" => Ok(KeyInput::ArrowUp),
        "arrowdown" | "down" => Ok(KeyInput::ArrowDown),
        "arrowleft" | "left" => Ok(KeyInput::ArrowLeft),
        "arrowright" | "right" => Ok(KeyInput::ArrowRight),
        "home" => Ok(KeyInput::Home),
        "end" => Ok(KeyInput::End),
        "space" => Ok(KeyInput::Space),
        "tab" => Ok(KeyInput::Tab),
        "enter" | "return" => Ok(KeyInput::Enter),
        "escape" | "esc" => Ok(KeyInput::Escape),
        "backspace" => Ok(KeyInput::Backspace),
        "delete" | "del" => Ok(KeyInput::Delete),
        _ => Err(MobiError::KeybindConfig(format!(
            "line {line_num}: unknown key '{key_part}'"
        ))),
    }
}

fn parse_action(rhs: &str, has_placeholder: bool, line_num: usize) -> Result<Action> {
    let parts: Vec<&str> = rhs.split_whitespace().collect();
    let cmd = parts[0].to_ascii_lowercase();
    let args = &parts[1..];

    let no_args = |action: Action| -> Result<Action> {
        if !args.is_empty() {
            return Err(MobiError::KeybindConfig(format!(
                "line {line_num}: action '{cmd}' takes no arguments"
            )));
        }
        Ok(action)
    };

    match cmd.as_str() {
        "toggle_invert" => no_args(Action::ToggleInvert),
        "toggle_fullscreen" | "fullscreen" => no_args(Action::ToggleFullscreen),
        "zoom_in" => no_args(Action::ZoomIn),
        "zoom_out" => no_args(Action::ZoomOut),
        "zoom_reset" => no_args(Action::ZoomReset),
        "fit_width" => no_args(Action::FitWidth),
        "fit_height" => no_args(Action::FitHeight),
        "activate_link_hints" | "link_hints" => no_args(Action::ActivateLinkHints),
        "toggle_sidebar" => no_args(Action::ToggleSidebar),
        "toggle_highlights_sidebar" => no_args(Action::ToggleHighlightsSidebar),
        "toggle_bookmarks_sidebar" => no_args(Action::ToggleBookmarksSidebar),
        "toggle_history_sidebar" => no_args(Action::ToggleHistorySidebar),
        "save_document" | "save" => no_args(Action::SaveDocument),
        "quit" | "close" => no_args(Action::Quit),
        "cancel" => no_args(Action::Cancel),
        "scroll_down" => no_args(Action::ScrollDown),
        "scroll_up" => no_args(Action::ScrollUp),
        "scroll_page_down" => no_args(Action::ScrollPageDown),
        "scroll_page_up" => no_args(Action::ScrollPageUp),
        "page_next" => no_args(Action::PageNext),
        "page_prev" => no_args(Action::PagePrev),
        "goto_top" => no_args(Action::GotoTop),
        "goto_bottom" => no_args(Action::GotoBottom),
        "highlight" => {
            if args.len() != 1 {
                return Err(MobiError::KeybindConfig(format!(
                    "line {line_num}: 'highlight' requires 1 colour argument (yellow, red, green, orange, blue)"
                )));
            }
            let color = HighlightColor::from_str_name(args[0]).ok_or_else(|| {
                MobiError::KeybindConfig(format!(
                    "line {line_num}: unknown highlight colour '{}' (expected yellow, red, green, orange, blue)",
                    args[0]
                ))
            })?;
            Ok(Action::Highlight(color))
        }
        "set_bookmark" => {
            let slot = parse_bookmark_slot(args, has_placeholder, &cmd, line_num)?;
            Ok(Action::SetBookmark(slot))
        }
        "jump_bookmark" => {
            let slot = parse_bookmark_slot(args, has_placeholder, &cmd, line_num)?;
            Ok(Action::JumpBookmark(slot))
        }
        other => Err(MobiError::KeybindConfig(format!(
            "line {line_num}: unknown action '{other}'"
        ))),
    }
}

fn parse_bookmark_slot(
    args: &[&str],
    has_placeholder: bool,
    cmd: &str,
    line_num: usize,
) -> Result<BookmarkSlot> {
    if args.len() != 1 {
        return Err(MobiError::KeybindConfig(format!(
            "line {line_num}: '{cmd}' requires 1 argument (<letter> or $letter)"
        )));
    }
    if args[0] == "$letter" {
        if !has_placeholder {
            return Err(MobiError::KeybindConfig(format!(
                "line {line_num}: '$letter' requires '<letter>' placeholder in the key sequence"
            )));
        }
        return Ok(BookmarkSlot::CapturedLetter);
    }
    let mut chars = args[0].chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Ok(BookmarkSlot::Fixed(c)),
        _ => Err(MobiError::KeybindConfig(format!(
            "line {line_num}: invalid bookmark letter '{}' (expected a-z, A-Z, or $letter)",
            args[0]
        ))),
    }
}

/// Detect ambiguous prefix/leaf collisions across sequences.
/// Exact triggers may specialize a `<letter>` placeholder at the same length,
/// but a shorter sequence must never be a prefix of a longer sequence.
fn validate_conflicts(rules: &[KeyBindingRule]) -> Result<()> {
    for (i, a) in rules.iter().enumerate() {
        for b in rules.iter().skip(i + 1) {
            if a.sequence.len() == b.sequence.len() {
                continue;
            }
            let (shorter, longer) = if a.sequence.len() < b.sequence.len() {
                (a, b)
            } else {
                (b, a)
            };
            let is_prefix = shorter
                .sequence
                .iter()
                .zip(longer.sequence.iter())
                .all(|(s, l)| triggers_overlap(s, l));
            if is_prefix {
                return Err(MobiError::KeybindConfig(format!(
                    "keybinding conflict between line {} and line {}: shorter sequence shadows longer sequence",
                    shorter.line, longer.line
                )));
            }
        }
    }
    Ok(())
}

fn triggers_overlap(a: &KeyTrigger, b: &KeyTrigger) -> bool {
    match (a, b) {
        (KeyTrigger::Exact(ca), KeyTrigger::Exact(cb)) => ca == cb,
        (KeyTrigger::Exact(c), KeyTrigger::LetterPlaceholder { ctrl, alt })
        | (KeyTrigger::LetterPlaceholder { ctrl, alt }, KeyTrigger::Exact(c)) => {
            *ctrl == c.ctrl
                && *alt == c.alt
                && matches!(c.key, KeyInput::Char(ch) if ch.is_ascii_alphabetic())
        }
        (
            KeyTrigger::LetterPlaceholder {
                ctrl: c1,
                alt: a1,
            },
            KeyTrigger::LetterPlaceholder {
                ctrl: c2,
                alt: a2,
            },
        ) => c1 == c2 && a1 == a2,
    }
}
