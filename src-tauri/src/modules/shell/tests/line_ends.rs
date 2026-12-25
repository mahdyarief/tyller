use super::LineEnds;

#[test]
fn a_terminals_line_ends_become_newlines_across_chunks() {
    let mut lines = LineEnds::default();
    let mut out = lines.feed(b"a\r\nb\r");
    out.extend(lines.feed(b"\nc\x1b[6n\rd\r"));
    out.extend(lines.feed(b"e"));
    assert_eq!(out, b"a\nb\nc\rd\re");
}
