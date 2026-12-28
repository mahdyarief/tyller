//! A single, create-only attachment to a live chat turn. Never accept a path.
use super::*;
use crate::modules::workspace::WorkspaceEnv;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::File,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        io::{AsRawFd, FromRawFd},
    },
};

mod outline;

const INVALID: &str = "mindmap_invalid";
const LIMIT: &str = "mindmap_limit";
const FAILED: &str = "mindmap_unavailable";
const STALE: &str = "stale_context";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    title: String,
    outline: String,
}

pub(in super::super) fn dispatch(
    app: &AppHandle,
    identity: &grant::VerifiedConnection,
    key: &TurnKey,
    arguments: Value,
    connected: &dyn Fn() -> bool,
) -> Result<Value, String> {
    let args: Args = serde_json::from_value(arguments).map_err(|_| INVALID)?;
    let map = Map::parse(args)?;
    let (file, change) = grant::authorized(
        app,
        identity,
        Some(grant::ReadTool::MindMap),
        |session, _| {
            if !connected() {
                return Err(STALE.into());
            }
            // A bad outline or duplicate request must not revoke other tools.
            Ok(create(&session.path, key, map))
        },
    )??;
    if let Some(index) = app.try_state::<fs::index::FileIndexState>() {
        index.note_change(&key.space.root);
    }
    publish(app, &key.space, &change);
    Ok(json!({"created":file,"message":"New mind map created. Earlier versions are unchanged."}))
}

struct Map {
    title: String,
    slug: String,
    document: String,
}

impl Map {
    fn parse(args: Args) -> Result<Self, String> {
        let title = args.title.trim();
        if title.is_empty()
            || title.chars().count() > 120
            || title.chars().any(char::is_control)
            || title.contains(['/', '\\'])
            || title.contains("..")
        {
            return Err(INVALID.into());
        }
        if args.outline.len() > 400_000 || args.outline.encode_utf16().count() > 100_000 {
            return Err(LIMIT.into());
        }
        let slug = title
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .chars()
            .take(48)
            .collect::<String>();
        let document = outline::document(title, &args.outline)?;
        ChatItem::check_message(&document).map_err(|_| INVALID)?;
        Ok(Self {
            title: title.into(),
            slug: if slug.is_empty() {
                "mind-map".into()
            } else {
                slug
            },
            document,
        })
    }
}

// Pin every directory before resolving the next component, including the root
// selected by the user. O_EXCL also rejects dangling symlinks at the leaf.
fn open_at(parent: &File, name: &std::ffi::OsStr, flags: i32) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: parent and NUL-terminated name are live; mode is supplied for O_CREAT.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o600 as libc::c_int,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn save(root: &str, map: &Map) -> Result<String, String> {
    let path = Path::new(root);
    if !path.is_absolute() || path.parent().is_none() {
        return Err(FAILED.into());
    }
    let mut parent = File::open("/").map_err(|_| FAILED)?;
    for part in path.strip_prefix("/").map_err(|_| FAILED)?.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(FAILED.into());
        };
        parent = open_at(&parent, name, libc::O_RDONLY | libc::O_DIRECTORY).map_err(|_| FAILED)?;
    }
    for n in 1..=100 {
        let name = if n == 1 {
            format!("{}.mm.md", map.slug)
        } else {
            format!("{}-{n}.mm.md", map.slug)
        };
        fs::readable_in(
            path.join(&name).to_str().ok_or(FAILED)?,
            &WorkspaceEnv::Local,
        )
        .map_err(|_| FAILED)?;
        let mut file = match open_at(
            &parent,
            name.as_ref(),
            libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY,
        ) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(FAILED.into()),
        };
        file.write_all(map.document.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| FAILED)?;
        return Ok(name);
    }
    Err(FAILED.into())
}

fn create(workspace: &Path, key: &TurnKey, map: Map) -> Result<(String, ChatChanged), String> {
    let handle = connect(workspace, &key.space)?;
    let mut writer = handle.lock()?;
    if writer.read_only
        || writer.index.active.as_ref() != Some(&key.turn)
        || writer.index.states.get(&key.turn) != Some(&TurnState::Running)
        || writer.index.generation != key.generation
    {
        return Err(STALE.into());
    }
    if writer.index.mapped_turn.as_ref() == Some(&key.turn) {
        return Err("mindmap_duplicate".into());
    }
    let file = save(&key.space.root, &map)?;
    let record = ChatRecord {
        version: 1,
        seq: 0,
        timestamp_ms: 0,
        revision: 0,
        turn: Some(key.turn.clone()),
        request: None,
        source: "tool".into(),
        engine: writer.index.engine.unwrap_or(registry::DEFAULT),
        model: None,
        item: ChatItem::MindMap {
            title: map.title,
            file: file.clone(),
        },
    };
    writer.write(vec![record])?;
    Ok((file, writer.metadata(key.activation).1))
}

#[cfg(test)]
mod tests;
