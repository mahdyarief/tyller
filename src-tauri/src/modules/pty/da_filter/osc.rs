use memchr::memchr;

use tyller_pty_core::terminal_colors::{diverged, push_color_reply, ColorState, Terminator};

pub(super) fn is_colour_osc(number: &[u8]) -> bool {
    matches!(
        number,
        b"4" | b"10" | b"11" | b"12" | b"104" | b"110" | b"111" | b"112"
    )
}

fn parse_index(text: &[u8]) -> Option<u8> {
    if text.is_empty() || text.len() > 3 || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.iter()
        .try_fold(0u16, |n, d| Some(n * 10 + u16::from(d - b'0')))
        .and_then(|n| u8::try_from(n).ok())
}

/// Answers `body` (an OSC without its terminator) when every part of it is a
/// query the theme can answer. Sets and resets are noted, never answered, so a
/// later query for a colour a program changed is left to the model that holds
/// the real value.
pub(super) fn answer_osc<F: FnMut(&[u8])>(
    colors: &ColorState,
    reply: &mut Vec<u8>,
    body: &[u8],
    terminator: Terminator,
    respond: &mut F,
) -> bool {
    let (number, args) = match memchr(b';', body) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let answered = match number {
        b"10" | b"11" | b"12" => {
            answer_dynamic(colors, reply, number[1] - b'0' + 10, args, terminator)
        }
        b"4" => answer_palette(colors, reply, args, terminator),
        b"104" => {
            match args {
                None => {
                    colors.clear_diverged(diverged::PALETTE_EXTENDED);
                    colors.mark_diverged(diverged::PALETTE_THEMED);
                }
                Some(args) => {
                    for index in args.split(|&b| b == b';').filter_map(parse_index) {
                        if index < 16 {
                            colors.mark_diverged(diverged::PALETTE_THEMED);
                        }
                    }
                }
            }
            false
        }
        b"110" | b"111" | b"112" => {
            colors.clear_diverged(diverged::dynamic(number[2] - b'0' + 10));
            false
        }
        _ => false,
    };
    if answered {
        respond(reply);
    }
    reply.clear();
    answered
}

/// Fills `reply` for `OSC <first> ; ? ; ? ...`; false when any part is a set
/// or cannot be answered from the theme.
fn answer_dynamic(
    colors: &ColorState,
    reply: &mut Vec<u8>,
    first: u8,
    args: Option<&[u8]>,
    terminator: Terminator,
) -> bool {
    let Some(args) = args else { return false };
    let theme = colors.snapshot();
    let mask = colors.diverged();
    let mut answerable = true;
    for (offset, item) in args.split(|&b| b == b';').enumerate() {
        let slot = first.saturating_add(u8::try_from(offset).unwrap_or(u8::MAX));
        if item != b"?" {
            colors.mark_diverged(diverged::dynamic(slot));
            answerable = false;
        } else if let Some(rgb) = theme
            .and_then(|theme| theme.dynamic(slot))
            .filter(|_| mask & diverged::dynamic(slot) == 0)
        {
            push_color_reply(reply, slot, rgb, terminator);
        } else {
            answerable = false;
        }
    }
    answerable
}

/// Fills `reply` for `OSC 4 ; <index> ; ? ; ...`.
fn answer_palette(
    colors: &ColorState,
    reply: &mut Vec<u8>,
    args: Option<&[u8]>,
    terminator: Terminator,
) -> bool {
    let Some(args) = args else { return false };
    let theme = colors.snapshot();
    let mask = colors.diverged();
    let mut answerable = theme.is_some();
    let mut pairs = 0;
    let mut items = args.split(|&b| b == b';');
    while let Some(index_text) = items.next() {
        let (Some(spec), Some(index)) = (items.next(), parse_index(index_text)) else {
            answerable = false;
            continue;
        };
        pairs += 1;
        match theme {
            Some(theme) if spec == b"?" && mask & diverged::palette(index) == 0 => {
                push_color_reply(
                    reply,
                    format_args!("4;{index}"),
                    theme.indexed(index),
                    terminator,
                );
            }
            _ => {
                if spec != b"?" {
                    colors.mark_diverged(diverged::palette(index));
                }
                answerable = false;
            }
        }
    }
    answerable && pairs > 0
}
