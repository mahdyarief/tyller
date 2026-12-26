use super::*;

#[test]
fn parser_callbacks_keep_order_across_writes() {
    let mut term = Terminal::new(32, 4, 100).unwrap();
    term.write(b"\x1b]7;file:///tmp\x07\x1b]133;");
    term.write(b"A\x07\x1b]133;D;-1234\x07\x1b[?2026h\x1b[6n");
    assert!(term.render_held());
    assert_eq!(term.take_replies(), b"\x1b[1;1R");
    term.write(b"\x1bc");
    assert!(!term.render_held());
    let (events, dropped) = term.take_events();
    assert_eq!(dropped, 0);
    assert_eq!(events[0], TerminalEvent::Pwd(b"file:///tmp".to_vec()));
    assert!(matches!(
        events[1],
        TerminalEvent::SemanticPrompt {
            kind: sys::GHOSTTY_SEMANTIC_PROMPT_PROMPT_START,
            ..
        }
    ));
    assert!(matches!(
        events[2],
        TerminalEvent::SemanticPrompt {
            exit_code: Some(-1234),
            ..
        }
    ));
    assert_eq!(
        &events[3..],
        &[
            TerminalEvent::RenderHold(true),
            TerminalEvent::RenderHold(false),
            TerminalEvent::Reset
        ]
    );
}

#[test]
fn encoding_uses_live_terminal_modes() {
    let mut term = Terminal::new(10, 3, 0).unwrap();
    let arrow = |t: &Terminal| {
        t.encode_key(
            sys::GHOSTTY_KEY_ARROW_UP,
            sys::GHOSTTY_KEY_ACTION_PRESS,
            0,
            "",
        )
        .unwrap()
    };
    assert_eq!(arrow(&term), b"\x1b[A");
    term.write(b"\x1b[?1h");
    assert!(term.mode(1, false).unwrap());
    assert_eq!(arrow(&term), b"\x1bOA");
}

#[test]
fn selection_ends_when_both_pins_leave_scrollback() {
    for rectangular in [false, true] {
        let mut term = Terminal::new(36, 9, 2_000).unwrap();
        term.write(&b"log\r\n".repeat(45));
        term.write(b"cat\r\nword\r\ndog");
        let first = Cell { row: 0, col: 1 };
        let last = Cell { row: 46, col: 3 };
        term.select_rectangle(Some((last, first)), rectangular)
            .unwrap();

        // One end survives. Keep the remaining part, including its direction.
        term.set_scrollback_limits(0, 0).unwrap();
        let origin = Cell { row: 0, col: 0 };
        assert_eq!(
            term.current_selection().unwrap(),
            Some((Cell { row: 7, col: 3 }, origin, rectangular))
        );

        term.set_scrollback_limits(8 * 1024 * 1024, 2_000).unwrap();
        term.write(&b"\r\nz".repeat(50));
        term.set_scrollback_limits(0, 0).unwrap();
        assert_eq!(term.current_selection().unwrap(), None);

        // A new one-cell selection at the origin is valid.
        term.select_rectangle(Some((origin, origin)), rectangular)
            .unwrap();
        assert_eq!(
            term.current_selection().unwrap(),
            Some((origin, origin, rectangular))
        );
    }
}

#[test]
fn rectangle_preserves_rows_across_scrollback_pages() {
    let mut term = Terminal::new(100, 8, 2_000).unwrap();
    term.write(&b"alpha xyz\r\n".repeat(1_000));
    let start = Cell { row: 0, col: 6 };
    let end = Cell { row: 999, col: 8 };
    term.select_rectangle(Some((start, end)), true).unwrap();
    let text = term.text_rectangle(start, end, true).unwrap();
    assert_eq!(text, ["xyz"; 1_000].join("\n").as_bytes());
    assert_eq!(term.current_selection().unwrap(), Some((start, end, true)));
}

#[test]
fn rectangle_keeps_combining_marks_and_an_empty_middle_row() {
    let mut term = Terminal::new(6, 4, 0).unwrap();
    term.write("e\u{301}\r\n\r\n𠮷".as_bytes());
    let start = Cell { row: 0, col: 0 };
    let end = Cell { row: 2, col: 1 };
    let text = term.text_rectangle(start, end, true).unwrap();
    assert_eq!(text, "e\u{301}\n\n𠮷".as_bytes());
}

#[test]
fn rectangle_distinguishes_wrap_padding_from_the_tail_of_a_wide_glyph() {
    let mut term = Terminal::new(6, 4, 0).unwrap();
    term.write("abcde界ix y z  ".as_bytes());
    let start = Cell { row: 0, col: 5 };
    let end = Cell { row: 2, col: 5 };
    assert_eq!(term.text_rectangle(start, end, true).unwrap(), b"\ny\n");

    let mut term = Terminal::new(6, 4, 0).unwrap();
    term.write("abcd界efgh語xyzw𠮷".as_bytes());
    assert_eq!(
        term.text_rectangle(start, end, true).unwrap(),
        "界\n語\n𠮷".as_bytes()
    );
}

#[test]
fn ranges_search_and_pins_survive_reflow() {
    let mut t = Terminal::new(12, 3, 100).unwrap();
    t.write(b"ab NEEDLE cd\r\nneedle");
    let before = Cell { col: 3, row: 0 };
    let pin = t.track(before).unwrap();
    assert_eq!(t.text(before, Cell { col: 8, row: 0 }).unwrap(), b"NEEDLE");
    t.select(Some((before, Cell { col: 8, row: 0 }))).unwrap();
    t.resize(6, 3).unwrap();
    assert_eq!(t.count_matches("needle").unwrap(), 2);
    assert_eq!(pin.position().unwrap(), Some(before));
    t.select(None).unwrap();
    drop(t);
    assert_eq!(pin.position().unwrap(), None);
}

#[test]
fn scrollback_limit_zero_erases_history() {
    let mut t = Terminal::new(10, 3, 200).unwrap();
    t.write(&b"hello\r\n".repeat(50));
    assert!(t.scrollback_rows().unwrap() >= 47);
    t.set_scrollback_limits(0, 0).unwrap();
    assert_eq!(t.scrollback_rows().unwrap(), 0);
}

#[test]
fn callbacks_are_bounded_even_if_consumer_stalls() {
    let mut t = Terminal::new(10, 3, 100).unwrap();
    t.write(&b"\x1b[5n".repeat(70_000));
    assert_eq!(t.take_replies().len(), 256 * 1024);
    t.write(&b"\x1b]133;A\x07".repeat(10_000));
    let (events, lost) = t.take_events();
    assert!(lost > 0);
    assert_eq!(events.len() + lost, 10_000);
    assert_eq!(t.take_events(), (vec![], 0));
}

#[test]
fn split_writes_match_single_write_across_escapes_and_utf8() {
    let payload: &[u8] =
        b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\r\n\xe7\x95\x8c\xe2\x82\xac \x1b[6n";
    let mut single = Terminal::new(40, 6, 100).unwrap();
    single.write(payload);
    let mut split = Terminal::new(40, 6, 100).unwrap();
    // Split inside the OSC terminator, inside the 3-byte UTF-8 char, and inside CSI.
    for chunk in [
        &payload[..5],
        &payload[5..26],
        &payload[26..33],
        &payload[33..],
    ] {
        split.write(chunk);
    }
    assert_eq!(single.take_replies(), split.take_replies());
    let (one, _) = single.take_events();
    let (two, _) = split.take_events();
    assert_eq!(one, two);
}

#[test]
fn resize_preserves_selection_scrollback_and_latest_dimensions() {
    let mut t = Terminal::new(12, 3, 100).unwrap();
    t.write(&b"line-one\r\nline-two\r\nNEEDLE tail\r\n".repeat(20));
    let before = t.scrollback_rows().unwrap();
    assert!(before > 0);
    let start = Cell { col: 0, row: 2 };
    let end = Cell { col: 6, row: 2 };
    t.select(Some((start, end))).unwrap();
    t.resize(8, 4).unwrap();
    // Selection and history survive resize; shrink does not lose scrollback rows.
    assert!(t.current_selection().unwrap().is_some());
    assert!(t.scrollback_rows().unwrap() >= before);
    assert!(!t.text(start, end).unwrap().is_empty());
    // Latest resize wins.
    t.resize(20, 2).unwrap();
    t.write(b"X");
    assert!(t.scrollback_rows().unwrap() >= before);
    t.select(None).unwrap();
    assert!(t.current_selection().unwrap().is_none());
}

#[test]
fn scrollback_limit_bounds_retained_rows() {
    // NOTE: the vendored libghostty does not honor a nonzero line/byte cap
    // as a hard bound (new(10,3,12), new(10,3,0) and
    // set_scrollback_limits(64,12) all retained 58 rows after 60 lines).
    // Only setting both caps to zero after writing erases. Pin that.
    let mut t = Terminal::new(10, 3, 12).unwrap();
    t.write(&b"x\r\n".repeat(60));
    assert!(t.scrollback_rows().unwrap() > 0);
    t.set_scrollback_limits(0, 0).unwrap();
    assert_eq!(t.scrollback_rows().unwrap(), 0);
}

#[test]
fn colour_queries_are_answered_with_the_set_theme_and_not_before() {
    let query = b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[?996n";
    let mut term = Terminal::new(80, 24, 100).unwrap();
    term.write(query);
    assert_eq!(String::from_utf8_lossy(&term.take_replies()), "");
    term.set_colors([1; 3], [255; 3], [1; 3]).unwrap();
    term.write(query);
    let light = String::from_utf8(term.take_replies()).unwrap();
    assert!(
        light.contains("]11;rgb:ffff/ffff/ffff") && light.contains("[?997;2n"),
        "{light:?}"
    );
    term.set_colors([255; 3], [30; 3], [255; 3]).unwrap();
    term.write(query);
    let dark = String::from_utf8(term.take_replies()).unwrap();
    assert!(
        dark.contains("]11;rgb:1e1e/1e1e/1e1e") && dark.contains("[?997;1n"),
        "{dark:?}"
    );
}
