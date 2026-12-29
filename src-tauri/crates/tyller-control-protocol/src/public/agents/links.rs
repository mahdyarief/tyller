//! The commits and pull requests of a task. A link is only a name: nothing here
//! or in the host opens or fetches it.

use serde_json::Value;

pub const MAX_LINKS: usize = 10;
const MAX_LINK: usize = 300;

/// A commit hash, `#12`, or the web address of a commit or a pull request.
pub fn is_link(text: &str) -> bool {
    if text.len() > MAX_LINK {
        return false;
    }
    if let Some(number) = text.strip_prefix('#') {
        return is_number(number);
    }
    let Some(rest) = text.strip_prefix("https://") else {
        return is_hash(text);
    };
    let parts: Vec<&str> = rest.split('/').collect();
    let [host, owner, name, kind, id] = parts[..] else {
        return false;
    };
    is_host(host)
        && is_name(owner)
        && is_name(name)
        && match kind {
            "pull" => is_number(id),
            "commit" => is_hash(id),
            _ => false,
        }
}

/// The hash in a link to a commit.
pub fn hash_of(link: &str) -> Option<&str> {
    let last = link.rsplit("/commit/").next()?;
    is_hash(last).then_some(last)
}

pub(super) fn list(value: &Value) -> Option<Value> {
    let links = value
        .as_array()
        .filter(|links| (1..=MAX_LINKS).contains(&links.len()))?;
    links
        .iter()
        .all(|link| link.as_str().is_some_and(is_link))
        .then(|| value.clone())
}

fn is_hash(text: &str) -> bool {
    (7..=40).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_number(text: &str) -> bool {
    !text.starts_with('0')
        && text.bytes().all(|b| b.is_ascii_digit())
        && text.parse::<u32>().is_ok()
}

fn is_host(text: &str) -> bool {
    text.contains('.')
        && text.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn is_name(text: &str) -> bool {
    (1..=100).contains(&text.len())
        && !text.starts_with('-')
        && !text.bytes().all(|b| b == b'.')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_commit_or_a_pull_request_is_a_link() {
        for good in [
            "983618b",
            "0123456789abcdef0123456789abcdef01234567",
            "#1",
            "https://github.com/o/r.js/pull/12",
            "https://git.example.org/o-1/_r/commit/983618b",
        ] {
            assert!(is_link(good), "{good}");
        }
        for bad in [
            "",
            "983618",
            "983618G",
            "983618B",
            "0123456789abcdef0123456789abcdef012345678",
            "#",
            "#0",
            "#99999999999",
            "983618b on main",
            "http://github.com/o/r/pull/1",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://github.com/o/r",
            "https://github.com/o/r/pull/1/files",
            "https://github.com/o/r/pull/1?x=1",
            "https://github.com/o/r/pull/1#x",
            "https://github.com/o/../pull/1",
            "https://me:token@github.com/o/r/pull/1",
            "https://github.com:8443/o/r/pull/1",
            "https://localhost/o/r/pull/1",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r\u{202e}/pull/1",
        ] {
            assert!(!is_link(bad), "{bad}");
        }
        assert_eq!(
            hash_of("https://github.com/o/r/commit/983618b"),
            Some("983618b")
        );
        assert_eq!(hash_of("983618b"), Some("983618b"));
        assert_eq!(hash_of("#1"), None);
    }
}
