use super::*;

pub(in super::super) fn check(text: &str) -> Result<(), String> {
    static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"(?ix) -----BEGIN[\x20\w]*PRIVATE[\x20]KEY|(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|AIza)[\w-]{8,}|bearer\s+\S+|(?:password|passwd|secret|token|cookie|api[_-]?key|authorization)["']?\s*[:=]\s*\S+|://[^/\s]+:[^/\s]+@|eyJ[\w-]+\.[\w-]+\.[\w-]+"#
    ).unwrap()
    });
    if SECRET.is_match(text) {
        return Err("memory_secret".into());
    }
    controls(text)
}

fn controls(text: &str) -> Result<(), String> {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(in super::super) fn fact(line: &str) -> &str {
    let text = line.trim().strip_prefix("- ").unwrap_or(line.trim());
    static DATE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2} ").unwrap());
    DATE.find(text).map_or(text, |m| &text[m.end()..]).trim()
}

/// The date a note saved now gets.
pub(in super::super) fn today() -> Result<String, String> {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_secs()
        / 86400;
    let (y, m, d) = civil_from_days(days as i64);
    Ok(format!("{y:04}-{m:02}-{d:02}"))
}

pub(in super::super) fn normalize(input: &str) -> Result<String, String> {
    let today = today()?;
    let mut seen = std::collections::HashSet::new();
    let mut lines = vec![];
    for line in input.lines().filter(|s| !s.trim().is_empty()) {
        let value = fact(line);
        if value.is_empty()
            || value.len() > 512
            || value.chars().any(char::is_control)
            || !seen.insert(value)
        {
            return Err(INVALID.into());
        }
        let raw = line.trim().strip_prefix("- ").unwrap_or(line.trim());
        let date = if raw.len() > value.len() && raw.get(10..11) == Some(" ") {
            raw[..10].to_owned()
        } else {
            today.clone()
        };
        lines.push(format!("- {date} {value}\n"));
    }
    lines.sort_by(|a, b| b[..12].cmp(&a[..12]));
    Ok(lines.concat())
}

// Gregorian UTC day conversion shared with the paste-image naming convention.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

const MASK: &str = "[Sensitive output withheld]";

static CREDENTIAL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r#"(?ixs)
        -----BEGIN[\x20\w]*PRIVATE[\x20]KEY.*?(?:-----END[\x20\w]*PRIVATE[\x20]KEY-----|\z)
        | (?P<url>://)[^/\s:@]*:[^/\s]+@
        | (?P<boundary>^|[^\w-])(?:sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|AIza)[\w-]{8,}
        | \beyJ[\w-]+\.[\w-]+\.[\w-]+
    "#,
    )
    .unwrap()
});

static LITERAL: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#"(?ix)
        (?:(?P<bearer>\bbearer)\s+|\b(?:password|passwd|secret|token|cookie|(?:api[_-]?)?key|authorization)["']?\s*[:=]\s*)
        (?P<quote>["']?)(?P<value>[a-z0-9_+/.~=-]{16,})
    "#).unwrap()
});

fn code_reference(value: &str) -> bool {
    // Recognize words and short version suffixes, never opaque hexadecimal values.
    static WORD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:[a-z]+(?:[A-Z][a-z]+)*|(?:[A-Z][a-z]+)+|[A-Z]+)(?:[vV]?\d{1,3}(?:[A-Z][a-z]+)*)?$").unwrap()
    });
    if value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    value
        .trim_start_matches(['.', '/', '_'])
        .split(['.', '/', '_', '-'])
        .all(|word| WORD.is_match(word))
}

fn secret_literal(text: &str, captures: &regex::Captures<'_>) -> bool {
    let value = captures.name("value").unwrap();
    let s = value.as_str();
    let quoted = !captures["quote"].is_empty();
    let digits = s.bytes().any(|b| b.is_ascii_digit());
    let letters = s.bytes().any(|b| b.is_ascii_alphabetic());
    if quoted {
        return digits && letters
            || s.bytes().any(|b| b.is_ascii_uppercase())
                && s.bytes().any(|b| b.is_ascii_lowercase());
    }
    digits
        && letters
        && (captures.name("bearer").is_some()
            || !text[value.end()..].trim_start().starts_with('(') && !code_reference(s))
}

impl ChatItem {
    pub(in super::super) fn streaming_text(text: &str) -> &str {
        // Hide an unfinished value before it is long enough for final detection.
        static VALUE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r#"(?ix)(?:\bbearer\s+|\b(?:password|passwd|secret|token|cookie|(?:api[_-]?)?key|authorization)["']?\s*[:=]\s*)\z"#).unwrap()
        });
        const PREFIXES: &[&str] = &[
            "sk-",
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
            "xoxb-",
            "xoxa-",
            "xoxp-",
            "xoxr-",
            "xoxs-",
            "akia",
            "aiza",
            "eyj",
            "-----begin",
        ];
        let before = text.trim_end_matches(|c: char| !c.is_whitespace());
        let word = &text[before.len()..];
        if word.is_empty() {
            return text;
        }
        let possible_key = word
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-'))
            .filter(|s| !s.is_empty())
            .any(|s| {
                PREFIXES.iter().any(|prefix| {
                    let n = s.len().min(prefix.len());
                    s.as_bytes()[..n].eq_ignore_ascii_case(&prefix.as_bytes()[..n])
                })
            });
        if possible_key || VALUE.is_match(before) || word.contains(['=', ':']) {
            before
        } else {
            text
        }
    }

    pub(in super::super) fn check_message(text: &str) -> Result<(), String> {
        if CREDENTIAL.is_match(text)
            || LITERAL
                .captures_iter(text)
                .any(|c| secret_literal(text, &c))
        {
            return Err("memory_secret".into());
        }
        controls(text)
    }

    pub(in super::super) fn redact_answer(text: &str) -> String {
        let normalized;
        let text = if controls(text).is_err() {
            normalized = text
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
                .collect::<String>();
            &normalized
        } else {
            text
        };
        let clean = CREDENTIAL.replace_all(text, |c: &regex::Captures<'_>| {
            if c.name("url").is_some() {
                format!("://{MASK}@")
            } else {
                format!("{}{MASK}", c.name("boundary").map_or("", |m| m.as_str()))
            }
        });
        let safe = LITERAL.replace_all(&clean, |c: &regex::Captures<'_>| {
            if secret_literal(&clean, c) {
                let start = c.get(0).unwrap().start();
                format!("{}{MASK}", &clean[start..c.name("value").unwrap().start()])
            } else {
                c[0].to_owned()
            }
        });
        safe.into_owned()
    }
}

#[test]
fn chat_permits_code_while_memory_remains_strict() {
    for text in [
        "token = getToken()",
        "password: string",
        "token = null",
        "Bearer token dipakai",
        "task-runner-sk-abcdefghij",
        "token = fetchApiVersion1234()",
        "token = process.env.API_TOKEN_V2",
        "token = response.data.accessToken2",
        "cookie = sessionCookieV2Name",
    ] {
        assert!(check(text).is_err());
        assert!(ChatItem::check_message(text).is_ok());
        assert_eq!(ChatItem::redact_answer(text), text);
    }
    let path = "key: feature/v2-login-page";
    assert!(ChatItem::check_message(path).is_ok());
    assert_eq!(ChatItem::redact_answer(path), path);
    assert_eq!(ChatItem::check_message("a\0b").unwrap_err(), INVALID);
}

#[test]
fn chat_rejects_and_masks_only_credentials() {
    for value in [
        "sk-abcdefghij",
        "ghp_abcdefghij",
        "eyJabc.def.ghi",
        "-----BEGIN RSA PRIVATE KEY-----\nsynthetic\n-----END RSA PRIVATE KEY-----",
        "https://user:synthetic@example.org",
        "Bearer abcdef0123456789",
        "token = abcdef0123456789abcd",
        "API_KEY=9f8a7c6b5d4e3f2a1b0c",
        "token = 0123456789abcdef",
        "Bearer sessionCookieV2Name",
        "token = 'response.data.accessToken2'",
        "key='0123456789abcdef'",
    ] {
        let text = format!("before {value} after");
        assert_eq!(ChatItem::check_message(&text).unwrap_err(), "memory_secret");
        let safe = ChatItem::redact_answer(&text);
        assert!(safe.starts_with("before ") && safe.ends_with(" after"));
        assert!(safe.contains(MASK) && !safe.contains(value));
    }
}
