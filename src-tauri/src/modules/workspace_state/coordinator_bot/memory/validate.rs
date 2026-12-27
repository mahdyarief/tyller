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

pub(in super::super) fn normalize(input: &str) -> Result<String, String> {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_secs()
        / 86400;
    let (y, m, d) = civil_from_days(days as i64);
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
            format!("{y:04}-{m:02}-{d:02}")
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
