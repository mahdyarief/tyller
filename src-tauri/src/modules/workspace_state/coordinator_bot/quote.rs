/// The first line of a reply. The chat page writes the quote into the message
/// (web/src/features/orchestration/coordinator-chat/replyQuote.ts).
const HEAD: &str = "> Replying to the earlier message from Coordinator:\n";

/// What the person typed, without the quoted answer. The Coordinator's words
/// never count as a request, a decision or a title of the person.
pub fn own_words(text: &str) -> &str {
    let Some(mut rest) = text
        .strip_prefix(HEAD)
        .filter(|quote| quote.starts_with('>'))
    else {
        return text;
    };
    while rest.starts_with('>') {
        rest = rest.split_once('\n').map_or("", |(_, next)| next);
    }
    rest.strip_prefix('\n').unwrap_or(rest)
}

#[test]
fn only_a_quote_in_the_chats_own_form_is_left_out() {
    let quoted = |rest: &str| format!("{HEAD}{rest}");
    assert_eq!(
        own_words(&quoted("> a\n>\n> b\n\nfix\n> mine")),
        "fix\n> mine"
    );
    assert_eq!(own_words(&quoted("> a")), "");
    for text in [quoted("fix"), "> a\n\nfix".into(), "fix".into()] {
        assert_eq!(own_words(&text), text);
    }
}
