use super::OutputRedaction;

#[test]
fn redacts_repeated_ids_across_every_read_boundary() {
    let id = b"fake-session-id";
    let raw = b"Keep fake-session-id fake-session-id and fake-sess";
    for split in 0..raw.len() {
        let mut filter = OutputRedaction::new(id);
        let mut output = filter.filter(&raw[..split], false).to_vec();
        output.extend_from_slice(filter.filter(&raw[split..], false));
        output.extend_from_slice(filter.filter(b"", true));
        assert_eq!(output, b"Keep [redacted] [redacted] and fake-sess");
    }
}
