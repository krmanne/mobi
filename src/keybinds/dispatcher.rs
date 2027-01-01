use std::time::{Duration, Instant};

use serde::Serialize;

use crate::keybinds::parser::{Action, BookmarkSlot, HighlightColor, KeyChord, KeyInput, Keymap};

/// Concrete action emitted after matching a full key sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "arg", rename_all = "snake_case")]
pub enum ResolvedAction {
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
    SetBookmark(char),
    JumpBookmark(char),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DispatchResult {
    Matched { action: ResolvedAction },
    Pending { prefix: String },
    NoMatch,
}

/// Stateful dispatcher handling single keys, modifiers, and multi-key sequences.
#[derive(Debug, Clone)]
pub struct KeyDispatcher {
    buffer: Vec<KeyChord>,
    last_key_at: Option<Instant>,
    sequence_timeout: Duration,
}

impl Default for KeyDispatcher {
    fn default() -> Self {
        Self::new(Duration::from_millis(1500))
    }
}

impl KeyDispatcher {
    pub fn new(sequence_timeout: Duration) -> Self {
        Self {
            buffer: Vec::new(),
            last_key_at: None,
            sequence_timeout,
        }
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.last_key_at = None;
    }

    pub fn feed(&mut self, chord: KeyChord, keymap: &Keymap) -> DispatchResult {
        if let Some(prev) = self.last_key_at
            && prev.elapsed() > self.sequence_timeout
        {
            self.buffer.clear();
        }

        // Escape always cancels an in-progress multi-key sequence cleanly.
        if !self.buffer.is_empty() && chord.key == KeyInput::Escape && !chord.ctrl && !chord.alt {
            self.clear();
            return DispatchResult::Matched {
                action: ResolvedAction::Cancel,
            };
        }

        self.buffer.push(chord);
        self.last_key_at = Some(Instant::now());

        let result = self.match_buffer(keymap);
        match &result {
            DispatchResult::Matched { .. } | DispatchResult::NoMatch => {
                self.clear();
            }
            DispatchResult::Pending { .. } => {}
        }
        result
    }

    fn match_buffer(&self, keymap: &Keymap) -> DispatchResult {
        // Exact rules take priority over `<letter>` placeholder rules at the same sequence length.
        let mut exact_match: Option<(&crate::keybinds::parser::KeyBindingRule, Option<char>)> =
            None;
        let mut wildcard_match: Option<(&crate::keybinds::parser::KeyBindingRule, Option<char>)> =
            None;
        let mut has_longer_prefix = false;

        for rule in keymap.rules() {
            if rule.sequence.len() < self.buffer.len() {
                continue;
            }
            let mut captured: Option<char> = None;
            let mut uses_placeholder = false;
            let mut matched = true;

            for (trigger, chord) in rule.sequence.iter().zip(self.buffer.iter()) {
                match trigger.matches(chord) {
                    Some(maybe_ch) => {
                        if trigger.is_placeholder() {
                            uses_placeholder = true;
                        }
                        if let Some(ch) = maybe_ch {
                            captured = Some(ch);
                        }
                    }
                    None => {
                        matched = false;
                        break;
                    }
                }
            }

            if !matched {
                continue;
            }

            if rule.sequence.len() == self.buffer.len() {
                if uses_placeholder {
                    wildcard_match = Some((rule, captured));
                } else {
                    exact_match = Some((rule, captured));
                }
            } else {
                has_longer_prefix = true;
            }
        }

        if let Some((rule, captured)) = exact_match.or(wildcard_match) {
            return DispatchResult::Matched {
                action: resolve_action(&rule.action, captured),
            };
        }

        if has_longer_prefix {
            let prefix = self
                .buffer
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            return DispatchResult::Pending { prefix };
        }

        DispatchResult::NoMatch
    }
}

fn resolve_action(action: &Action, captured: Option<char>) -> ResolvedAction {
    match action {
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
        Action::SetBookmark(BookmarkSlot::CapturedLetter) => {
            ResolvedAction::SetBookmark(captured.unwrap_or('a'))
        }
        Action::JumpBookmark(BookmarkSlot::Fixed(c)) => ResolvedAction::JumpBookmark(*c),
        Action::JumpBookmark(BookmarkSlot::CapturedLetter) => {
            ResolvedAction::JumpBookmark(captured.unwrap_or('a'))
        }
    }
}
