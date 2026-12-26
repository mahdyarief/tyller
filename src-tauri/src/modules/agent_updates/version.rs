//! SemVer precedence. Build metadata is ignored, numeric prerelease identifiers
//! precede text, and stable releases sort after all prereleases of that core.
#[derive(PartialOrd, Ord, PartialEq, Eq)]
enum Identifier<'a> {
    Number(u64),
    Text(&'a str),
}

#[derive(PartialOrd, Ord, PartialEq, Eq)]
struct Version<'a>([u64; 3], bool, Vec<Identifier<'a>>);

fn number(s: &str) -> Option<u64> {
    if s.len() > 1 && s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse(raw: &str) -> Option<Version<'_>> {
    let raw = raw.strip_prefix('v').unwrap_or(raw);
    let core = match raw.split_once('+') {
        Some((version, build)) if build.split('.').all(identifier) => version,
        Some(_) => return None,
        None => raw,
    };
    let mut pre = Vec::new();
    let mut parts = core.splitn(2, '-');
    let mut fields = parts.next()?.split('.');
    let values = [
        number(fields.next()?)?,
        number(fields.next()?)?,
        number(fields.next()?)?,
    ];
    if fields.next().is_some() {
        return None;
    }
    if let Some(suffix) = parts.next() {
        for id in suffix.split('.') {
            if !identifier(id) {
                return None;
            }
            pre.push(if id.bytes().all(|b| b.is_ascii_digit()) {
                Identifier::Number(number(id)?)
            } else {
                Identifier::Text(id)
            });
        }
    }
    Some(Version(values, pre.is_empty(), pre))
}

pub(super) fn installed(output: &str) -> Option<String> {
    let mut tokens = output.split_whitespace();
    let first = tokens.next()?;
    let raw = match first.to_ascii_lowercase().as_str() {
        "codex-cli" | "opencode" | "kilo" | "pi" | "grok" | "claude" | "commandcode" | "agy"
        | "freebuff" | "openclaude" => tokens.next()?,
        _ => first,
    };
    parse(raw)?;
    if raw.len() > 96
        || !matches!(
            tokens.collect::<Vec<_>>().as_slice(),
            [] | ["(Claude", "Code)"] | ["(OpenClaude)"]
        )
    {
        return None;
    }
    Some(raw.trim_start_matches('v').into())
}

pub(super) fn newer(current: &str, latest: &str) -> bool {
    latest.len() <= 96 && matches!((parse(current),parse(latest)),(Some(a),Some(b)) if a < b)
}

#[test]
fn precedence() {
    for (a, b, expected) in [
        ("v1.2.3", "1.2.4", true),
        ("1.2.3+foo", "1.2.3+bar", false),
        ("1.0.0-rc.2", "1.0.0-rc.10", true),
        ("1.0.0-rc", "1.0.0", true),
        ("1.0.0", "1.0.0-beta", false),
        ("2.0.0", "1.9.9", false),
        ("garbage", "1.2.3", false),
        ("1.2.3", "v2.0", false),
        ("1.2.3", "2.0.0-01", false),
        ("1.2.3", "2.0.0+", false),
        ("01.0.0", "2.0.0", false),
    ] {
        assert_eq!(newer(a, b), expected, "{a} {b}");
    }
    assert_eq!(installed("codex-cli v1.2.3\n").as_deref(), Some("1.2.3"));
    assert_eq!(installed("2.0.1 (Claude Code)").as_deref(), Some("2.0.1"));
    assert_eq!(installed("error: node 1.2.3"), None);
}
