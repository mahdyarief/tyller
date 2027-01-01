//! Fixed names only. All mutations run under the Space writer lock.
use super::{super::worker_request::fingerprint, *};
use std::{
    fs as disk,
    io::{Read, Write},
    path::Path,
    sync::LazyLock,
};

pub(super) const INVALID: &str = "memory_invalid";
pub(super) const CONFLICT: &str = "memory_conflict";
pub(super) const IO: &str = "memory_unavailable";
const LIMIT: usize = super::MEMORY_BYTES;
const TOPICS: usize = 16;
pub(super) const STATE: &str = "memory-state.json";
mod recall;
pub(super) mod review;
pub(super) use recall::Recall;
mod validate;
pub(super) use validate::{check, fact, normalize, today};

pub(super) fn dir(c: &Context) -> Result<PathBuf, String> {
    journal::directory(&c.workspace, &c.space)
}

fn topic(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && !matches!(
            name,
            "index" | "instructions" | "aux" | "nul" | "con" | "prn"
        )
        && !((name.starts_with("com") || name.starts_with("lpt"))
            && name.len() == 4
            && name.as_bytes()[3].is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn regular_dir(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(IO.into()),
    }
}

pub(super) fn topics(dir: &Path) -> Result<Vec<String>, String> {
    let root = dir.join("memory");
    let mut names = vec![];
    if regular_dir(&root)? {
        for entry in disk::read_dir(root).map_err(|_| IO)?.take(TOPICS + 1) {
            let entry = entry.map_err(|_| IO)?;
            let name = entry.file_name();
            let slug = name
                .to_str()
                .and_then(|s| s.strip_suffix(".md"))
                .filter(|s| topic(s))
                .ok_or(INVALID)?;
            if !entry.file_type().map_err(|_| IO)?.is_file() || names.len() >= TOPICS {
                return Err(INVALID.into());
            }
            names.push(slug.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn path(dir: &Path, doc: &str) -> Result<(PathBuf, usize), String> {
    if !regular_dir(dir)? {
        return Err(IO.into());
    }
    Ok(match doc {
        "index" => (dir.join("MEMORY.md"), LIMIT),
        "instructions" => (dir.join("SOUL.md"), 2048),
        name if topic(name) => {
            regular_dir(&dir.join("memory"))?;
            (dir.join("memory").join(format!("{name}.md")), 8192)
        }
        _ => return Err(INVALID.into()),
    })
}

pub(super) fn read(path: &Path, max: usize) -> Result<Option<String>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= max as u64 => {}
        _ => return Err(IO.into()),
    }
    let mut opts = disk::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|_| IO)?;
    let meta = file.metadata().map_err(|_| IO)?;
    if !meta.is_file() {
        return Err(IO.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(IO.into());
        }
    }
    let mut text = String::new();
    file.take(max as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| IO)?;
    if text.len() > max {
        return Err(INVALID.into());
    }
    Ok(Some(text))
}

pub(super) fn replace(path: &Path, text: &str) -> Result<(), String> {
    let parent = path.parent().ok_or(IO)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| IO)?;
    temp.write_all(text.as_bytes()).map_err(|_| IO)?;
    temp.as_file().sync_all().map_err(|_| IO)?;
    temp.persist(path).map_err(|_| IO)?;
    #[cfg(unix)]
    disk::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| IO)?;
    Ok(())
}

pub(super) struct Document {
    pub name: String,
    pub text: String,
    pub revision: String,
    pub legacy: bool,
}
impl Document {
    pub fn load(dir: &Path, name: &str) -> Result<Self, String> {
        let (file, max) = path(dir, name)?;
        let data = read(&file, max)?;
        let legacy = if name == "index" && data.is_none() {
            read(&dir.join("notes.md"), LIMIT)?.filter(|t| !t.is_empty())
        } else {
            None
        };
        let modified = if data.is_some() {
            Some(
                file.symlink_metadata()
                    .and_then(|m| m.modified())
                    .map_err(|_| IO)?,
            )
        } else {
            None
        };
        let revision = fingerprint((dir, name, &data, &legacy, modified))?;
        let old = legacy.is_some();
        let text = data.or(legacy).unwrap_or_default();
        check(&text)?;
        Ok(Self {
            name: name.into(),
            text,
            revision,
            legacy: old,
        })
    }
    pub fn reply(self, dir: &Path, author: Option<MemoryAuthor>) -> Result<ChatReply, String> {
        Ok(ChatReply::Memory {
            author,
            document: self.name,
            text: self.text,
            revision: self.revision,
            legacy: self.legacy,
            topics: topics(dir)?,
        })
    }
    pub fn save(&self, dir: &Path, text: &str) -> Result<Self, String> {
        let (file, max) = path(dir, &self.name)?;
        if text.len() > max {
            return Err(INVALID.into());
        }
        check(text)?;
        let value = if self.name == "index" {
            normalize(text)?
        } else {
            text.to_owned()
        };
        if value.len() > max {
            return Err(INVALID.into());
        }
        if topic(&self.name) {
            let names = topics(dir)?;
            if names.len() == TOPICS && !names.contains(&self.name) {
                return Err(INVALID.into());
            }
            let root = dir.join("memory");
            if !regular_dir(&root)? {
                #[cfg(unix)]
                let created = {
                    use std::os::unix::fs::DirBuilderExt;
                    disk::DirBuilder::new().mode(0o700).create(root)
                };
                #[cfg(not(unix))]
                let created = disk::create_dir(root);
                created.map_err(|_| IO)?;
            }
        }
        let current = Self::load(dir, &self.name)?;
        if current.revision != self.revision {
            return Err(CONFLICT.into());
        }
        // A retry must not advance the topic mtime and invalidate this turn.
        if !self.legacy && !value.is_empty() && current.text == value {
            return Ok(current);
        }
        if topic(&self.name) && value.is_empty() {
            if file.try_exists().map_err(|_| IO)? {
                disk::remove_file(file).map_err(|_| IO)?
            }
        } else {
            replace(&file, &value)?;
            if self.legacy && read(&dir.join("notes.md"), LIMIT)?.as_ref() == Some(&self.text) {
                disk::remove_file(dir.join("notes.md")).map_err(|_| IO)?;
            }
        }
        Self::load(dir, &self.name)
    }
}

// Keep whole lines, measuring escaped JSON bytes including the truncation notice.
pub(super) fn notes(dir: &Path) -> Result<String, String> {
    let doc = Document::load(dir, "index")?;
    let recall = Recall::load(dir)?;
    let mut out = recall.redact(&format!("Topics: {}", topics(dir)?.join(", ")));
    if doc.legacy {
        return Ok(out);
    }
    let mut bytes = serde_json::to_string(&out).map_err(|_| IO)?.len();
    let mut lines = doc.text.lines().enumerate();
    while let Some((i, line)) = lines.next() {
        bytes += serde_json::to_string(line).map_err(|_| IO)?.len();
        if i >= 200 || bytes > 2800 {
            out.push_str(&format!("\n[{} lines omitted]", 1 + lines.count()));
            break;
        }
        out.push('\n');
        out.push_str(&recall.redact(line));
    }
    Ok(out)
}

pub(super) fn digest(dir: &Path) -> Result<String, String> {
    let mut revisions = vec![
        Document::load(dir, "index")?.revision,
        Document::load(dir, "instructions")?.revision,
    ];
    for topic in topics(dir)? {
        let meta = dir
            .join("memory")
            .join(&topic)
            .with_extension("md")
            .symlink_metadata()
            .map_err(|_| IO)?;
        revisions.push(fingerprint((
            topic,
            meta.len(),
            meta.modified().map_err(|_| IO)?,
        ))?);
    }
    revisions.extend(Recall::revision(dir)?);
    fingerprint(revisions)
}

#[cfg(test)]
mod tests;
