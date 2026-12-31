pub mod config;
pub mod dispatcher;
pub mod parser;

pub use config::{DEFAULT_KEYBINDS_CONF, KeybindManager, KeybindReloadReport, SingleBindingDto};
pub use dispatcher::{DispatchResult, KeyDispatcher, ResolvedAction};
pub use parser::{
    Action, BookmarkSlot, HighlightColor, KeyChord, KeyInput, KeySequence, KeyTrigger, Keymap,
    parse_keybinds,
};
