use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::types::SessionAgent;
use crate::modules::agent_resume::valid_session_id;

#[derive(Clone)]
pub(super) struct Session {
    pub agent: SessionAgent,
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
    pub branch: Option<String>,
    pub last_active_at: u64,
}

impl Session {
    /// Metadata can itself mention an ID, for example in a user-supplied title.
    /// Strip our session's ID before constructing anything page-visible.
    pub fn public_text(&self, text: &str) -> String {
        text.replace(&self.id, "[redacted]")
    }
}

fn visible_line(value: &str) -> Option<String> {
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let line: String = line.chars().filter(|c| !c.is_control()).take(160).collect();
    (!line.is_empty() && !line.starts_with('<')).then_some(line)
}

fn nested_text(value: &Value) -> Option<String> {
    value.as_str().and_then(visible_line).or_else(|| {
        value.as_array()?.iter().find_map(|block| {
            matches!(block["type"].as_str(), Some("text" | "input_text"))
                .then(|| visible_line(block["text"].as_str()?))
                .flatten()
        })
    })
}

const HEAD_BYTES: u64 = 512 * 1024;
const TAIL_BYTES: u64 = 256 * 1024;

fn visit_window(
    reader: &mut impl BufRead,
    limit: u64,
    skip_first: bool,
    visit: &mut impl FnMut(Value),
) -> Option<()> {
    let mut line = Vec::new();
    let mut count = 0;
    let mut oversized = skip_first;
    while count < limit {
        let buffer = reader.fill_buf().ok()?;
        if buffer.is_empty() {
            if !oversized {
                if let Ok(value) = serde_json::from_slice(&line) {
                    visit(value);
                }
            }
            break;
        }
        let newline = buffer.iter().position(|&byte| byte == b'\n');
        let len = newline.map_or(buffer.len(), |index| index + 1);
        // Bound memory even when the last tool result was several megabytes.
        if !oversized && line.len() + len <= TAIL_BYTES as usize {
            line.extend_from_slice(&buffer[..len]);
        } else {
            oversized = true;
        }
        reader.consume(len);
        count += len as u64;
        if newline.is_some() {
            if !oversized {
                if let Ok(value) = serde_json::from_slice(&line) {
                    visit(value);
                }
            }
            line.clear();
            oversized = false;
        }
    }
    Some(())
}

fn json_lines(path: &Path, include_tail: bool, mut visit: impl FnMut(Value)) -> Option<u64> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let mut reader = BufReader::new(file);
    let length = metadata.len();
    if include_tail && length > HEAD_BYTES + TAIL_BYTES {
        visit_window(&mut reader, HEAD_BYTES, false, &mut visit)?;
        reader.seek(SeekFrom::Start(length - TAIL_BYTES)).ok()?;
        visit_window(&mut reader, TAIL_BYTES, true, &mut visit)?;
    } else {
        let limit = if include_tail {
            HEAD_BYTES + TAIL_BYTES
        } else {
            HEAD_BYTES
        };
        visit_window(&mut reader, limit, false, &mut visit)?;
    }
    metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

fn claude(path: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?.to_owned();
    if !valid_session_id(&id) {
        return None;
    }
    let mut cwd = None;
    let mut branch = None;
    let mut prompt = None;
    let mut custom = None;
    let mut automatic = None;
    let last_active_at = json_lines(path, true, |record| {
        if record["sessionId"]
            .as_str()
            .is_some_and(|value| value != id)
        {
            return;
        }
        match record["type"].as_str() {
            Some("custom-title") => custom = record["customTitle"].as_str().and_then(visible_line),
            Some("ai-title") => automatic = record["aiTitle"].as_str().and_then(visible_line),
            Some("summary") if automatic.is_none() => {
                automatic = record["summary"].as_str().and_then(visible_line);
            }
            Some("user" | "assistant") => {
                if record["isSidechain"].as_bool() == Some(true) {
                    return;
                }
                if cwd.is_none() {
                    cwd = record["cwd"]
                        .as_str()
                        .filter(|path| Path::new(path).is_absolute())
                        .map(PathBuf::from);
                }
                if let Some(name) = record["gitBranch"].as_str().and_then(visible_line) {
                    branch = Some(name);
                }
                if prompt.is_none() && record["type"] == "user" && record["isMeta"] != true {
                    prompt = nested_text(&record["message"]["content"]);
                }
            }
            _ => {}
        }
    })?;
    Some(Session {
        agent: SessionAgent::Claude,
        id,
        cwd: cwd?,
        title: custom
            .or(automatic)
            .or(prompt)
            .unwrap_or_else(|| "Claude Code session".into()),
        branch,
        last_active_at,
    })
}

fn codex(path: &Path) -> Option<Session> {
    let mut identity = None;
    let mut prompt = None;
    let mut fallback = None;
    let last_active_at = json_lines(path, false, |record| {
        let payload = &record["payload"];
        match record["type"].as_str() {
            Some("session_meta") if identity.is_none() => {
                let (Some(id), Some(cwd)) = (payload["id"].as_str(), payload["cwd"].as_str())
                else {
                    return;
                };
                if valid_session_id(id)
                    && Path::new(cwd).is_absolute()
                    && !payload["source"].is_object()
                {
                    identity = Some((
                        id.to_owned(),
                        PathBuf::from(cwd),
                        payload["git"]["branch"].as_str().and_then(visible_line),
                    ));
                }
            }
            Some("event_msg") if prompt.is_none() && payload["type"] == "user_message" => {
                prompt = payload["message"].as_str().and_then(visible_line);
            }
            Some("response_item") if fallback.is_none() && payload["role"] == "user" => {
                fallback = nested_text(&payload["content"]);
            }
            _ => {}
        }
    })?;
    let (id, cwd, branch) = identity?;
    Some(Session {
        agent: SessionAgent::Codex,
        id,
        cwd,
        title: prompt
            .or(fallback)
            .unwrap_or_else(|| "Codex session".into()),
        branch,
        last_active_at,
    })
}

/// What a file held at a size and time, so a search reads only changed files.
type Known = HashMap<PathBuf, (u64, SystemTime, Option<Session>)>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);

fn collect(
    root: &Path,
    depth: u8,
    read: fn(&Path) -> Option<Session>,
    known: &Known,
    found: &mut Known,
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            collect(&path, depth - 1, read, known, found);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            let Some((size, changed)) = entry
                .metadata()
                .ok()
                .and_then(|meta| Some((meta.len(), meta.modified().ok()?)))
            else {
                continue;
            };
            let session = match known.get(&path) {
                Some((s, c, session)) if (*s, *c) == (size, changed) => session.clone(),
                _ => read(&path),
            };
            found.insert(path, (size, changed, session));
        }
    }
}

pub(super) fn scan(claude_home: &Path, codex_home: &Path) -> Vec<Session> {
    let mut known = KNOWN.lock().unwrap();
    let mut found = Known::new();
    for (root, depth, read) in [
        (
            claude_home.join("projects"),
            1,
            claude as fn(&Path) -> Option<Session>,
        ),
        (codex_home.join("sessions"), 3, codex),
        (codex_home.join("archived_sessions"), 0, codex),
    ] {
        collect(&root, depth, read, &known, &mut found);
    }
    let sessions = found
        .values()
        .filter_map(|(_, _, session)| session.clone())
        .collect();
    *known = found;
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(root: &Path, relative: &str, rows: &[Value]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut data = rows
            .iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        data.push_str("{\"partial\":");
        fs::write(path, data).unwrap();
    }

    #[test]
    fn claude_prefers_the_latest_custom_title_and_skips_sidechains() {
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("project");
        fixture(
            home.path(),
            ".claude/projects/example/claude-fixture.jsonl",
            &[
                json!({"type":"user","cwd":"/wrong","isSidechain":true}),
                json!({"type":"user","cwd":cwd,"sessionId":"claude-fixture","gitBranch":"work","message":{"content":"First prompt"}}),
                json!({"type":"custom-title","customTitle":"Earlier title"}),
                json!({"type":"ai-title","aiTitle":"Automatic"}),
                json!({"type":"custom-title","customTitle":"Latest title claude-fixture"}),
            ],
        );
        let rows = scan(&home.path().join(".claude"), &home.path().join(".codex"));
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.agent, SessionAgent::Claude);
        assert_eq!(row.cwd, cwd);
        assert_eq!(row.public_text(&row.title), "Latest title [redacted]");
        assert_eq!(row.branch.as_deref(), Some("work"));
        assert!(row.last_active_at > 0);
    }

    #[test]
    fn claude_keeps_title_updates_at_the_end_of_large_history() {
        use std::io::Write;

        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("fixture.jsonl");
        let head = json!({"type":"user", "cwd":home.path(), "message":{"content":"First prompt"}});
        let tail = json!({"type":"custom-title","customTitle":"Last title"});
        let mut writer = File::create(&file).unwrap();
        writeln!(writer, "{head}").unwrap();
        writer
            .write_all(&vec![b'x'; (HEAD_BYTES + TAIL_BYTES) as usize])
            .unwrap();
        writeln!(writer, "\n{tail}").unwrap();
        assert_eq!(claude(&file).unwrap().title, "Last title");
    }

    #[test]
    fn a_changed_or_deleted_file_is_not_answered_from_memory() {
        let home = tempfile::tempdir().unwrap();
        let (claude_home, codex_home) = (home.path().join(".claude"), home.path().join(".codex"));
        let file = ".claude/projects/example/fixture.jsonl";
        let titles = || {
            let rows = scan(&claude_home, &codex_home);
            rows.into_iter().map(|row| row.title).collect::<Vec<_>>()
        };
        let prompt =
            |text: &str| json!({"type":"user","cwd":home.path(),"message":{"content":text}});
        fixture(home.path(), file, &[prompt("First")]);
        assert_eq!(titles(), ["First"]);
        assert_eq!(titles(), ["First"]);
        fixture(home.path(), file, &[prompt("Another prompt")]);
        assert_eq!(titles(), ["Another prompt"]);
        fs::remove_file(home.path().join(file)).unwrap();
        assert!(titles().is_empty());
    }

    #[test]
    fn codex_reads_dated_rollouts_and_archives_without_sqlite() {
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("project");
        fixture(
            home.path(),
            ".codex/sessions/2026/12/24/rollout.jsonl",
            &[
                json!({"type":"session_meta","payload":{"id":"codex-fixture","cwd":cwd,"source":"cli","git":{"branch":"main"}}}),
                json!({"type":"response_item","payload":{"role":"user","content":[{"type":"input_text","text":"<environment_context>"}]}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"  Fix\n layout "}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"Second prompt"}}),
            ],
        );
        fixture(
            home.path(),
            ".codex/archived_sessions/rollout.jsonl",
            &[json!({"type":"session_meta","payload":{"id":"archive","cwd":cwd}})],
        );
        fixture(
            home.path(),
            ".codex/sessions/bad.jsonl",
            &[json!({"type":"session_meta","payload":{"id":"--help","cwd":cwd}})],
        );
        let rows = scan(&home.path().join(".claude"), &home.path().join(".codex"));
        assert_eq!(rows.len(), 2);
        let row = rows.iter().find(|row| row.id == "codex-fixture").unwrap();
        assert_eq!(row.agent, SessionAgent::Codex);
        assert_eq!(row.cwd, cwd);
        assert_eq!(row.title, "Fix layout");
        assert_eq!(row.branch.as_deref(), Some("main"));
        assert!(rows.iter().any(|row| row.id == "archive"));
    }
}
