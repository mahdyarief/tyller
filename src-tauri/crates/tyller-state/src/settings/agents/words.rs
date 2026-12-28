pub fn argument_words(text: &str, windows: bool) -> Option<Vec<String>> {
    if text.chars().any(char::is_control) || text.encode_utf16().count() > 256 {
        return None;
    }
    let (_, mut words) = split_command(&format!("agent {text}"), windows)?;
    words.remove(0);
    Some(words)
}

type SplitCommand = (Vec<(String, String)>, Vec<String>);

/// Splits a command into leading `NAME=value` pairs and at least one word.
/// `None` for anything only a shell can run: refusing beats passing `$HOME`
/// or `|` on as literal text. On Windows a backslash is a path separator.
pub fn split_command(command: &str, windows: bool) -> Option<SplitCommand> {
    split_at_program(command, windows).map(|(parts, _)| parts)
}

/// Keep the byte boundary for inserting switches before subcommands without
/// reformatting the original command or changing its quoting.
pub fn split_at_program(command: &str, windows: bool) -> Option<(SplitCommand, usize)> {
    let mut end = 0;
    let (mut env, mut words) = (Vec::new(), Vec::<String>::new());
    let mut chars = command.chars().peekable();
    loop {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut word = String::new();
        // Where an unquoted NAME ends, when this word starts with `NAME=`.
        let mut equals = None;
        let mut quoted = false;
        while let Some(c) = chars.next_if(|c| !matches!(c, ' ' | '\t')) {
            match c {
                '\'' => {
                    quoted = true;
                    loop {
                        match chars.next()? {
                            '\'' if windows && chars.next_if_eq(&'\'').is_some() => word.push('\''),
                            '\'' => break,
                            c => word.push(c),
                        }
                    }
                }
                '"' => {
                    quoted = true;
                    loop {
                        match chars.next()? {
                            '"' => break,
                            '$' | '`' => return None,
                            '\\' if !windows => {
                                let next = chars.next()?;
                                if !matches!(next, '"' | '\\' | '$' | '`') {
                                    word.push('\\');
                                }
                                word.push(next);
                            }
                            c => word.push(c),
                        }
                    }
                }
                '\\' if !windows => {
                    quoted = true;
                    word.push(chars.next()?);
                }
                '#' if word.is_empty() && !quoted => return None,
                c if c.is_control() || "|&;<>()$`*?[]{}~!".contains(c) => return None,
                c => {
                    if c == '=' && !quoted && equals.is_none() {
                        equals = Some(word.len());
                    }
                    word.push(c);
                }
            }
        }
        match equals {
            Some(at) if words.is_empty() && is_env_name(&word[..at]) => {
                env.push((word[..at].to_owned(), word[at + 1..].to_owned()));
            }
            _ => {
                if words.is_empty() {
                    end = command.len() - chars.clone().map(char::len_utf8).sum::<usize>();
                }
                words.push(word);
            }
        }
    }
    const SHELL_ONLY: [&str; 9] = [
        "", ".", "alias", "builtin", "cd", "command", "eval", "exec", "source",
    ];
    let program = words.first()?;
    (!SHELL_ONLY.contains(&program.as_str())).then_some(((env, words), end))
}

pub fn is_env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
