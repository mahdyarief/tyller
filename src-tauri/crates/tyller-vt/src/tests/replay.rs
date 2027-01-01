use super::*;

const COLS: u16 = 40;
const ROWS: u16 = 8;

/// Everything a viewer sees or types into, as text that can be compared.
fn seen(term: &Terminal) -> String {
    String::from_utf8_lossy(&term.freeze().unwrap().replay().unwrap()).into_owned()
}

fn fed(parts: &[&[u8]]) -> Terminal {
    let mut term = Terminal::new(COLS, ROWS, 1000).unwrap();
    for part in parts {
        term.write(part);
    }
    term
}

fn returned(term: &Terminal) -> Terminal {
    fed(&[&term.freeze().unwrap().replay().unwrap()])
}

/// A shell with scrollback, then a program that set itself up once and since
/// then printed only changes.
fn program(enter: &str) -> Vec<u8> {
    let mut out = String::new();
    for line in 0..30 {
        out += &format!("\x1b[3{}mline {line}\x1b[0m\r\n", line % 8);
    }
    out += "$ opencode";
    out += enter;
    out += "\x1b[?25l\x1b[?1h\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[?2004h\x1b[>1u";
    out += "\x1b[48;2;20;30;40m\x1b[2J\x1b[H\x1b[38;2;255;255;255mtitle \u{4f60}\u{597d}";
    out += "\x1b[8;1H\x1b[48;2;90;0;0m\x1b[K status\x1b[0m\x1b[2;7r";
    for step in 0..200 {
        out += &format!(
            "\x1b[{};{}H\x1b[38;2;{};9;9mx{step}\x1b[0m",
            2 + step % 6,
            1 + step % 30,
            step
        );
    }
    out.into_bytes()
}

#[test]
fn a_full_screen_program_comes_back_whole_and_leaves_to_its_shell() {
    for (enter, leave) in [
        ("\x1b[?1049h", "\x1b[?1049l"),
        ("\x1b[?1047h", "\x1b[?1047l"),
        ("\x1b[?47h", "\x1b[?47l"),
    ] {
        let mut stayed = fed(&[&program(enter)]);
        let mut back = returned(&stayed);
        assert_eq!(seen(&back), seen(&stayed), "{enter:?}");
        for mode in [1, 25, 1000, 1002, 1004, 1006, 2004] {
            assert_eq!(
                back.mode(mode, false),
                stayed.mode(mode, false),
                "mode {mode}"
            );
        }
        assert!(!back.mode(25, false).unwrap() && back.mode(1000, false).unwrap());
        // It goes on with changes only, then ends.
        let more = b"\x1b[5;5H\x1b[44mmore\x1b[7;1H\n\x1b[0mlast".as_slice();
        stayed.write(more);
        back.write(more);
        assert_eq!(seen(&back), seen(&stayed), "{enter:?} after more output");
        for term in [&mut stayed, &mut back] {
            term.write(format!("\x1b[r\x1b[?25h\x1b[?1000l{leave}\r\n$ ").as_bytes());
        }
        assert_eq!(seen(&back), seen(&stayed), "{enter:?} after leaving");
        assert!(seen(&back).contains("line 3") && seen(&back).contains("$ opencode"));
        assert_eq!(back.scrollback_rows(), stayed.scrollback_rows());
    }
}

#[test]
fn a_return_inside_any_sequence_finishes_it() {
    for sequence in [
        "\x1b[38;2;255;128;7;48;2;1;2;3mA",
        "\x1b]8;id=a;https://example.com\x1b\\link\x1b]8;;\x07B",
        "\u{4f60}\u{1f600}\u{e9}C",
        "\x1b[?25;1006;2004hD",
        "\x1b[?1049lE",
        "\x1bPq#0\x1b\\F",
    ] {
        let start = program("\x1b[?1049h");
        for at in 0..=sequence.len() {
            let (before, after) = sequence.as_bytes().split_at(at);
            let mut stayed = fed(&[&start, before]);
            let mut back = returned(&stayed);
            stayed.write(after);
            back.write(after);
            assert_eq!(seen(&back), seen(&stayed), "{sequence:?} cut at {at}");
        }
    }
}

#[test]
fn a_shell_keeps_its_scrollback_and_cursor() {
    let long = "w".repeat(usize::from(COLS) * 2 + 5);
    let mut text: String = (0..300).map(|n| format!("row {n}\r\n")).collect();
    text += &format!("{long}\r\n\x1b[2J\x1b[H$ \x1b[?2004h");
    let mut stayed = fed(&[text.as_bytes()]);
    let mut back = returned(&stayed);
    assert_eq!(back.scrollback_rows(), stayed.scrollback_rows());
    for term in [&mut stayed, &mut back] {
        term.write(b"typed");
        term.resize(COLS + 20, ROWS).unwrap();
    }
    assert_eq!(seen(&back), seen(&stayed));
}

#[test]
fn reconnect_reconstructs_visible_kitty_pixels_without_moving_the_cursor() {
    use crate::RenderBridge;
    for enter in [b"".as_slice(), b"\x1b[?1049h"] {
        let mut original = fed(&[]);
        original.set_pixel_size(320, 128).unwrap();
        original.write(enter);
        original
            .write(b"\x1b[3;7H\x1b_Ga=T,i=4,p=9,f=24,s=2,v=1,c=3,r=2,C=1;/wAAAP8A\x1b\\\x1b[5;3H");
        let mut restored = fed(&[]);
        restored.set_pixel_size(320, 128).unwrap();
        let bytes = original.freeze().unwrap().replay().unwrap();
        restored.write(&bytes);
        let mut first = RenderBridge::new().unwrap();
        let mut next = RenderBridge::new().unwrap();
        let a = first.capture(&mut original).unwrap();
        let b = next.capture(&mut restored).unwrap();
        assert!(!a.images.is_empty());
        assert_eq!(a.images, b.images);
        assert_eq!(a.cursor, b.cursor);
        assert!(restored.take_replies().is_empty());
    }
}
