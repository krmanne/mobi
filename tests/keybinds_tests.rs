use std::time::Duration;

use mobi::app::normalize_dom_chord;
use mobi::keybinds::{
    DEFAULT_KEYBINDS_CONF, DispatchResult, HighlightColor, KeyChord, KeyDispatcher, KeyInput,
    KeybindManager, ResolvedAction, parse_keybinds,
};
use tempfile::TempDir;

#[test]
fn parses_default_keybinds_and_dispatches_all_defaults() {
    let keymap = parse_keybinds(DEFAULT_KEYBINDS_CONF).expect("default keybinds must parse");
    let mut dispatcher = KeyDispatcher::new(Duration::from_secs(5));

    // General single-key and modifier bindings
    let invert = normalize_dom_chord(false, false, false, "i").unwrap();
    assert_eq!(
        dispatcher.feed(invert, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ToggleInvert
        }
    );

    let fullscreen = normalize_dom_chord(false, false, false, "f").unwrap();
    assert_eq!(
        dispatcher.feed(fullscreen, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ToggleFullscreen
        }
    );

    // Shift+w vs lowercase w
    let lower_w = normalize_dom_chord(false, false, false, "w").unwrap();
    assert_eq!(dispatcher.feed(lower_w, &keymap), DispatchResult::NoMatch);

    let shift_w = normalize_dom_chord(false, false, true, "W").unwrap();
    assert_eq!(
        dispatcher.feed(shift_w, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::FitWidth
        }
    );

    // Shift+h toggles Highlights sidebar without colliding with lowercase `h` highlight prefix
    let shift_h = normalize_dom_chord(false, false, true, "H").unwrap();
    assert_eq!(
        dispatcher.feed(shift_h, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ToggleHighlightsSidebar
        }
    );

    // Shift+m toggles Bookmarks sidebar without colliding with lowercase `m` bookmark prefix
    let shift_m = normalize_dom_chord(false, false, true, "M").unwrap();
    assert_eq!(
        dispatcher.feed(shift_m, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ToggleBookmarksSidebar
        }
    );

    // Shift+o toggles History sidebar
    let shift_o = normalize_dom_chord(false, false, true, "O").unwrap();
    assert_eq!(
        dispatcher.feed(shift_o, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ToggleHistorySidebar
        }
    );

    // Shift+l activates link-hint mode without colliding with lowercase l
    let shift_l = normalize_dom_chord(false, false, true, "L").unwrap();
    assert_eq!(
        dispatcher.feed(shift_l, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ActivateLinkHints
        }
    );

    // '+' on US keyboards arrives with shift=true from DOM KeyboardEvent
    let plus = normalize_dom_chord(false, false, true, "+").unwrap();
    assert_eq!(
        dispatcher.feed(plus, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ZoomIn
        }
    );

    let minus = normalize_dom_chord(false, false, false, "-").unwrap();
    assert_eq!(
        dispatcher.feed(minus, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ZoomOut
        }
    );

    let wheel_down = normalize_dom_chord(true, false, false, "ScrollDown").unwrap();
    assert_eq!(
        dispatcher.feed(wheel_down, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ZoomIn
        }
    );

    let wheel_up = normalize_dom_chord(true, false, false, "ScrollUp").unwrap();
    assert_eq!(
        dispatcher.feed(wheel_up, &keymap),
        DispatchResult::Matched {
            action: ResolvedAction::ZoomOut
        }
    );

    // Highlighting sequences: h + {y, r, g, o, b}
    for (ch, expected_color) in [
        ("y", HighlightColor::Yellow),
        ("r", HighlightColor::Red),
        ("g", HighlightColor::Green),
        ("o", HighlightColor::Orange),
        ("b", HighlightColor::Blue),
    ] {
        let h = normalize_dom_chord(false, false, false, "h").unwrap();
        assert!(matches!(
            dispatcher.feed(h, &keymap),
            DispatchResult::Pending { .. }
        ));
        let c = normalize_dom_chord(false, false, false, ch).unwrap();
        assert_eq!(
            dispatcher.feed(c, &keymap),
            DispatchResult::Matched {
                action: ResolvedAction::Highlight(expected_color)
            }
        );
    }

    // Bookmark set & jump across all alphabetic letters
    for letter in 'a'..='z' {
        let m = normalize_dom_chord(false, false, false, "m").unwrap();
        assert!(matches!(
            dispatcher.feed(m, &keymap),
            DispatchResult::Pending { .. }
        ));
        let k = KeyChord {
            ctrl: false,
            alt: false,
            shift: false,
            key: KeyInput::Char(letter),
        };
        assert_eq!(
            dispatcher.feed(k, &keymap),
            DispatchResult::Matched {
                action: ResolvedAction::SetBookmark(letter)
            }
        );

        let j = normalize_dom_chord(false, false, false, "j").unwrap();
        assert!(matches!(
            dispatcher.feed(j, &keymap),
            DispatchResult::Pending { .. }
        ));
        let k2 = KeyChord {
            ctrl: false,
            alt: false,
            shift: false,
            key: KeyInput::Char(letter),
        };
        assert_eq!(
            dispatcher.feed(k2, &keymap),
            DispatchResult::Matched {
                action: ResolvedAction::JumpBookmark(letter)
            }
        );
    }
}

#[test]
fn rejects_prefix_conflicts_and_invalid_rules_with_clear_errors() {
    let conflict = "j = quit\nj <letter> = jump_bookmark $letter\n";
    let err = parse_keybinds(conflict).unwrap_err().to_string();
    assert!(err.contains("conflict"), "unexpected error: {err}");

    let bad_color = "h p = highlight purple\n";
    let err = parse_keybinds(bad_color).unwrap_err().to_string();
    assert!(err.contains("line 1") && err.contains("purple"), "{err}");

    let bad_action = "x = nonexistent_cmd\n";
    let err = parse_keybinds(bad_action).unwrap_err().to_string();
    assert!(err.contains("unknown action"), "{err}");

    let missing_eq = "i toggle_invert\n";
    let err = parse_keybinds(missing_eq).unwrap_err().to_string();
    assert!(err.contains("line 1"), "{err}");
}

#[test]
fn live_reload_retains_last_valid_keymap_on_invalid_edit() {
    let dir = TempDir::new().unwrap();
    let conf_path = dir.path().join("keybinds.conf");

    let (manager, init_report) = KeybindManager::load_or_init(&conf_path).unwrap();
    assert!(init_report.ok);
    let initial_count = init_report.rule_count;

    // Write invalid config
    std::fs::write(&conf_path, "z = bogus_action\n").unwrap();
    let bad_report = manager.reload_from_disk();
    assert!(!bad_report.ok);
    assert!(bad_report.error.is_some());
    // Retained previous valid rules
    assert_eq!(manager.snapshot().rules().len(), initial_count);

    // Fix config with custom binding
    std::fs::write(&conf_path, "k = zoom_in\nj <letter> = jump_bookmark $letter\n").unwrap();
    let good_report = manager.reload_from_disk();
    assert!(good_report.ok);
    assert_eq!(good_report.rule_count, 2);

    let mut disp = KeyDispatcher::default();
    let chord = normalize_dom_chord(false, false, false, "k").unwrap();
    assert_eq!(
        disp.feed(chord, &manager.snapshot()),
        DispatchResult::Matched {
            action: ResolvedAction::ZoomIn
        }
    );
}
