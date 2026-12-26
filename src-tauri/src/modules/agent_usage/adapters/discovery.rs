use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::super::opaque;
use super::{CODEX_MAX_DEPTH, DISCOVERY_BUDGET, FIND_BUDGET, MAX_SUBAGENT_LOGS};

pub(in crate::modules::agent_usage) fn discover(
    provider: &str,
    home: &Path,
    root: &Path,
    session: &str,
) -> Option<PathBuf> {
    let session = session.trim().to_ascii_lowercase();
    if !is_uuid(&session) {
        return None;
    }
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" => discover_claude(home, root, &session),
        "codex" => discover_codex(home, &session),
        _ => None,
    }
}

fn is_uuid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    value.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

pub(super) fn claude_project_dir_name(root: &Path) -> String {
    root.to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn contained_regular(base: &Path, candidate: &Path) -> Option<PathBuf> {
    let base_canon = fs::canonicalize(base).ok()?;
    let relative = candidate.strip_prefix(base).ok()?;
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return None;
    }
    let mut cursor = base.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        if !matches!(component, Component::Normal(_)) {
            return None;
        }
        cursor.push(component.as_os_str());
        let meta = fs::symlink_metadata(&cursor).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if index + 1 == components.len() {
            if !meta.file_type().is_file() {
                return None;
            }
        } else if !meta.file_type().is_dir() {
            return None;
        }
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if !canonical.starts_with(&base_canon) {
        return None;
    }
    Some(canonical)
}

fn discover_claude(home: &Path, root: &Path, session: &str) -> Option<PathBuf> {
    let claude_home = home.join(".claude");
    let base = claude_home.join("projects");
    if !real_dir(&claude_home) || !real_dir(&base) {
        return None;
    }
    let file_name = format!("{session}.jsonl");
    let encoded_roots = claude_roots(root);
    for encoded in &encoded_roots {
        if let Some(found) = contained_regular(&base, &base.join(encoded).join(&file_name)) {
            return Some(found);
        }
    }
    // Bounded scan of immediate project dirs for sessions started in a subdirectory of root.
    let mut dirs: Vec<PathBuf> = fs::read_dir(&base)
        .ok()?
        .flatten()
        .take(DISCOVERY_BUDGET)
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !in_claude_roots(&encoded_roots, name) || !real_dir(&dir) {
            continue;
        }
        if let Some(found) = contained_regular(&base, &dir.join(&file_name)) {
            return Some(found);
        }
    }
    None
}

/// Raw ids of the sessions whose opaque ids are in `wanted`, found by the names
/// of the log files: the ledger itself keeps no raw id.
pub(in crate::modules::agent_usage) fn find_sessions(
    provider: &str,
    home: &Path,
    root: &Path,
    wanted: &BTreeSet<&str>,
) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut check = |path: &Path| {
        let Some(stem) = path.file_stem().and_then(|n| n.to_str()) else {
            return;
        };
        let id = stem
            .len()
            .checked_sub(36)
            .and_then(|start| stem.get(start..))
            .map(str::to_ascii_lowercase)
            .filter(|id| is_uuid(id));
        if let Some(id) = id {
            let hashed = opaque(&id);
            if wanted.contains(hashed.as_str()) {
                found.insert(hashed, id);
            }
        }
    };
    let mut stack = match provider {
        "claude" => {
            let base = home.join(".claude").join("projects");
            let encoded = claude_roots(root);
            sorted_entries(&base)
                .into_iter()
                .filter(|dir| {
                    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    in_claude_roots(&encoded, name)
                })
                .map(|dir| (dir, CODEX_MAX_DEPTH))
                .collect()
        }
        "codex" => ["archived_sessions", "sessions"]
            .map(|name| (home.join(".codex").join(name), 0))
            .to_vec(),
        _ => Vec::new(),
    };
    // Days sort by name, so the newest logs come first.
    let mut budget = FIND_BUDGET;
    while let Some((dir, depth)) = stack.pop() {
        if !real_dir(&dir) {
            continue;
        }
        for path in sorted_entries(&dir) {
            if budget == 0 {
                return found;
            }
            budget -= 1;
            if path.extension().is_some_and(|ext| ext == "jsonl") {
                check(&path);
            } else if depth < CODEX_MAX_DEPTH {
                stack.push((path, depth + 1));
            }
        }
    }
    found
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    paths.sort();
    paths
}

fn claude_roots(root: &Path) -> Vec<String> {
    let mut encoded = vec![claude_project_dir_name(root)];
    if let Ok(canonical) = fs::canonicalize(root) {
        if canonical != root {
            encoded.push(claude_project_dir_name(&canonical));
        }
    }
    encoded
}

/// A project folder of the root itself or of a folder inside it.
fn in_claude_roots(encoded: &[String], name: &str) -> bool {
    encoded.iter().any(|root| {
        name.strip_prefix(root.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// Logs of the subagents a Claude session started, in a folder named after it.
/// True when there are more than are read.
pub(in crate::modules::agent_usage) fn subagent_logs(
    provider: &str,
    log: &Path,
) -> (Vec<PathBuf>, bool) {
    let own = log.with_extension("");
    let dir = own.join("subagents");
    if provider != "claude" || !real_dir(&own) || !real_dir(&dir) {
        return (Vec::new(), false);
    }
    let mut logs: Vec<PathBuf> = sorted_entries(&dir)
        .into_iter()
        .filter(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("agent-") && name.ends_with(".jsonl")
        })
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
        .collect();
    let more = logs.len() > MAX_SUBAGENT_LOGS;
    logs.truncate(MAX_SUBAGENT_LOGS);
    (logs, more)
}

pub(super) fn uuid_v7_day(session: &str) -> Option<(i64, u32, u32)> {
    let bytes = session.as_bytes();
    if bytes.len() != 36 || bytes[14] != b'7' {
        return None;
    }
    let hi = u32::from_str_radix(session.get(0..8)?, 16).ok()?;
    let lo = u32::from_str_radix(session.get(9..13)?, 16).ok()?;
    let ms = ((hi as u64) << 16) | lo as u64;
    Some(civil_from_days((ms / 86_400_000) as i64))
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn codex_matches(base: &Path, dir: &Path, suffix: &str, plain: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .take(DISCOVERY_BUDGET)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(suffix) || name == plain {
                contained_regular(base, &entry.path())
            } else {
                None
            }
        })
        .collect();
    matches.sort();
    matches
}

fn discover_codex(home: &Path, session: &str) -> Option<PathBuf> {
    let codex_home = home.join(".codex");
    if !real_dir(&codex_home) {
        return None;
    }
    let sessions = codex_home.join("sessions");
    let archives = codex_home.join("archived_sessions");
    let suffix = format!("-{session}.jsonl");
    let plain = format!("{session}.jsonl");
    if real_dir(&sessions) {
        if let Some((year, month, day)) = uuid_v7_day(session) {
            let year_dir = sessions.join(format!("{year:04}"));
            let month_dir = year_dir.join(format!("{month:02}"));
            let day_dir = month_dir.join(format!("{day:02}"));
            if real_dir(&year_dir) && real_dir(&month_dir) && real_dir(&day_dir) {
                let mut matches = codex_matches(&sessions, &day_dir, &suffix, &plain);
                if let Some(found) = matches.pop() {
                    return Some(found);
                }
            }
        }
    }
    for base in [sessions, archives] {
        if !real_dir(&base) {
            continue;
        }
        let mut budget = DISCOVERY_BUDGET;
        let mut stack: Vec<(PathBuf, usize)> = vec![(base.clone(), 0)];
        let mut matches: Vec<PathBuf> = Vec::new();
        while budget > 0 {
            let Some((dir, depth)) = stack.pop() else {
                break;
            };
            if depth > CODEX_MAX_DEPTH {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut child_dirs = Vec::new();
            for entry in entries.flatten() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.file_type().is_dir() {
                    child_dirs.push(path);
                    continue;
                }
                if !meta.file_type().is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(&suffix) || name == plain {
                    if let Some(found) = contained_regular(&base, &path) {
                        matches.push(found);
                    }
                }
            }
            child_dirs.sort();
            for child in child_dirs.into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
        matches.sort();
        if let Some(found) = matches.pop() {
            return Some(found);
        }
    }
    None
}
