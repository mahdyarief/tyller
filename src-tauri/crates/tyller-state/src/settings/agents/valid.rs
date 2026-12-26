//! Checks what the owner typed.

use std::collections::BTreeMap;

use super::super::types::normalized_command;
use super::{builtin_agents, AgentBrief, MAX_LABEL, MAX_WORKSPACES};

/// A label as an agent id: at most 46 characters, so a number still fits.
pub(super) fn slug(label: &str) -> String {
    let mut slug = String::new();
    for c in label.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => slug.push(c),
            'à'..='å' | 'ā' | 'ă' | 'ą' => slug.push('a'),
            'ç' | 'ć' | 'č' => slug.push('c'),
            'ď' | 'đ' => slug.push('d'),
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => slug.push('e'),
            'ğ' => slug.push('g'),
            'ì'..='ï' | 'ī' | 'ı' => slug.push('i'),
            'ł' => slug.push('l'),
            'ñ' | 'ń' | 'ň' => slug.push('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => slug.push('o'),
            'ř' => slug.push('r'),
            'ś' | 'ş' | 'š' | 'ș' => slug.push('s'),
            'ß' => slug.push_str("ss"),
            'ť' | 'ț' => slug.push('t'),
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => slug.push('u'),
            'ý' | 'ÿ' => slug.push('y'),
            'ź' | 'ż' | 'ž' => slug.push('z'),
            // A combining accent belongs to the letter before it.
            '\u{300}'..='\u{36f}' => {}
            _ if slug.is_empty() || slug.ends_with('-') => {}
            _ => slug.push('-'),
        }
    }
    slug.truncate(MAX_LABEL);
    let slug = slug.trim_end_matches('-');
    if !slug.contains(|c: char| c.is_ascii_lowercase()) {
        return "agent".into();
    }
    if slug.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("agent-{slug}");
    }
    slug.to_owned()
}

pub(super) fn is_builtin(id: &str) -> bool {
    builtin_agents().iter().any(|agent| agent.id == id)
}

pub(super) fn valid_label(label: &str) -> Result<String, String> {
    let label = label.trim();
    if label.is_empty()
        || label.encode_utf16().count() > MAX_LABEL
        || label.chars().any(|c| c.is_ascii_control())
    {
        return Err(format!(
            "An agent needs a single-line name of 1 to {MAX_LABEL} characters"
        ));
    }
    Ok(label.to_owned())
}

pub(super) fn valid_command(command: &str) -> Result<String, String> {
    normalized_command(command)
        .map(str::to_owned)
        .ok_or_else(|| "An agent needs a single-line command of 1 to 256 characters".into())
}

pub(super) fn valid_options(
    brief: Option<&AgentBrief>,
    model_flag: Option<&String>,
) -> Result<(), String> {
    let brief_flag = match brief {
        Some(AgentBrief::Flag { flag }) => Some(flag),
        _ => None,
    };
    for flag in brief_flag.into_iter().chain(model_flag) {
        if flag.len() > 64
            || !flag.starts_with('-')
            || !flag.contains(|c: char| c.is_ascii_alphanumeric())
            || !flag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("An option looks like --prompt or -p".into());
        }
    }
    Ok(())
}

pub(super) fn valid_workspaces(
    commands: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    if commands.len() > MAX_WORKSPACES {
        return Err(format!(
            "At most {MAX_WORKSPACES} workspace commands per agent"
        ));
    }
    commands
        .into_iter()
        .map(|(scope, command)| {
            let name = |prefix, max| {
                scope.strip_prefix(prefix).is_some_and(|name: &str| {
                    (1..=max).contains(&name.encode_utf16().count())
                        && !name.chars().any(|c| c.is_ascii_control())
                })
            };
            let ssh = name("ssh:", 255) && !scope.contains(char::is_whitespace);
            if scope != "local" && !name("wsl:", 128) && !ssh {
                return Err("Unknown workspace for an agent command".into());
            }
            let command = valid_command(&command)?;
            Ok((scope, command))
        })
        .collect()
}
