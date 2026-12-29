use super::{fingerprint, ChatItem, ChatRecord, Index, RECORD_BYTES};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub segment: u64,
    pub offset: u64,
    pub len: usize,
}

pub(super) struct Disk {
    pub(super) dir: PathBuf,
    lock: File,
    pub segment: u64,
    pub offset: u64,
    pub bytes: u64,
    #[cfg(test)]
    pub full: bool,
}

fn private(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if !f.metadata()?.is_file() || f.metadata()?.nlink() != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

pub(super) fn sync(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn check(dir: &Path) -> io::Result<()> {
    check_files(dir, true)
}
fn check_files(dir: &Path, root: bool) -> io::Result<()> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        if root
            && (e.file_name() == "memory" || e.file_name() == "media")
            && e.file_type()?.is_dir()
        {
            check_files(&e.path(), false)?;
            continue;
        }
        if !e.file_type()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if e.metadata()?.nlink() != 1 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
    }
    Ok(())
}

pub(super) fn remove(dir: &Path) -> io::Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    check(dir)?;
    let lock = private(&dir.join("writer.lock"))?;
    lock.try_lock()?;
    fs::remove_dir_all(dir)?;
    sync(dir.parent().unwrap())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Line<T> {
    first: u64,
    record: T,
    checksum: String,
}

pub(super) fn encode(record: &ChatRecord) -> io::Result<Vec<u8>> {
    encode_range(record.seq, record)
}

fn encode_range(first: u64, record: &ChatRecord) -> io::Result<Vec<u8>> {
    let checksum = fingerprint((first, record)).map_err(io::Error::other)?;
    let mut line = serde_json::to_vec(&Line {
        first,
        record,
        checksum,
    })?;
    line.push(b'\n');
    Ok(line)
}

pub(super) fn decode(line: &[u8]) -> io::Result<(u64, ChatRecord)> {
    let Line {
        first,
        record,
        checksum,
    }: Line<ChatRecord> = serde_json::from_slice(line)?;
    if record.version != 1
        || first > record.seq
        || fingerprint((first, &record)).map_err(io::Error::other)? != checksum
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((first, record))
}

impl Disk {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut private = builder;
            private.mode(0o700);
            private
        };
        match builder.create(dir) {
            Ok(()) => sync(dir.parent().unwrap())?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        check(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let lock = private(&dir.join("writer.lock"))?;
        lock.try_lock()?;
        if !dir.join("notes.md").try_exists()? {
            private(&dir.join("MEMORY.md"))?;
        }
        let mut segment = 0;
        for e in fs::read_dir(dir)? {
            let name = e?.file_name();
            if let Some(id) = name.to_string_lossy().strip_suffix(".jsonl") {
                let n = id.parse::<u64>().map_err(io::Error::other)?;
                if format!("{n:016}") != id {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                segment = segment.max(n);
            }
        }
        Ok(Self {
            dir: dir.into(),
            lock,
            segment,
            offset: 0,
            bytes: 0,
            #[cfg(test)]
            full: false,
        })
    }

    pub fn archive(&self, parent: &Path, index: &Index) -> io::Result<PathBuf> {
        if parent.canonicalize()?.starts_with(self.dir.canonicalize()?) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        check(&self.dir)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("coordinator-archive-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let archive = builder.tempdir_in(parent)?;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == "memory" && entry.file_type()?.is_dir() {
                let dest = archive.path().join("memory");
                fs::create_dir(&dest)?;
                for slug in super::super::memory::topics(&self.dir).map_err(io::Error::other)? {
                    let doc = super::super::memory::Document::load(&self.dir, &slug)
                        .map_err(io::Error::other)?;
                    let mut file = private(&dest.join(format!("{slug}.md")))?;
                    file.write_all(doc.text.as_bytes())?;
                    file.sync_all()?;
                }
                sync(&dest)?;
            }
            if name == "MEMORY.md" || name == "SOUL.md" || name == "notes.md" {
                // External edits must pass the same checks before making another copy.
                let text = super::super::memory::read(&entry.path(), super::super::MEMORY_BYTES)
                    .map_err(io::Error::other)?
                    .ok_or(io::ErrorKind::NotFound)?;
                super::super::memory::check(&text).map_err(io::Error::other)?;
                let mut out = private(&archive.path().join(name))?;
                out.write_all(text.as_bytes())?;
                out.sync_all()?;
            } else if name.to_string_lossy().ends_with(".jsonl") {
                let mut out = private(&archive.path().join(name))?;
                io::copy(&mut File::open(entry.path())?, &mut out)?;
                out.sync_all()?;
            }
        }
        super::media::archive(&self.dir, archive.path(), index).map_err(io::Error::other)?;
        sync(archive.path())?;
        sync(parent)?;
        Ok(archive.keep())
    }

    pub fn path(&self, n: u64) -> PathBuf {
        self.dir.join(format!("{n:016}.jsonl"))
    }

    pub fn read(&self, pos: Position) -> io::Result<ChatRecord> {
        let mut f = File::open(self.path(pos.segment))?;
        f.seek(SeekFrom::Start(pos.offset))?;
        let mut line = vec![0; pos.len];
        f.read_exact(&mut line)?;
        decode(&line).map(|(_, record)| record)
    }

    pub fn append(&mut self, data: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if self.full {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut f = private(&self.path(self.segment))?;
        if f.seek(SeekFrom::End(0))? != self.offset {
            return Err(io::ErrorKind::InvalidData.into());
        }
        f.write_all(data)?;
        f.sync_all()?;
        if self.offset == 0 {
            sync(&self.dir)?
        }
        self.offset += data.len() as u64;
        self.bytes += data.len() as u64;
        Ok(())
    }

    fn replace(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        temp.write_all(data)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        sync(&self.dir)
    }

    pub fn checkpoint(&self, index: &Index) -> io::Result<()> {
        self.replace(&self.dir.join("index.json"), &serde_json::to_vec(index)?)
    }

    /// Replaces a segment by the same records with other text.
    pub fn rewrite(
        &mut self,
        segment: u64,
        rows: &[(u64, ChatRecord)],
    ) -> io::Result<(u64, Vec<(u64, Position)>)> {
        let mut data = Vec::new();
        let mut positions = Vec::new();
        for (first, r) in rows {
            let line = encode_range(*first, r)?;
            let (offset, len) = (data.len() as u64, line.len());
            positions.push((
                r.seq,
                Position {
                    segment,
                    offset,
                    len,
                },
            ));
            data.extend(line);
        }
        let path = self.path(segment);
        let old = path.metadata()?.len();
        self.replace(&path, &data)?;
        self.bytes = self.bytes.saturating_sub(old) + data.len() as u64;
        Ok((data.len() as u64, positions))
    }

    // Only neighboring deltas can be folded without moving text past decisions.
    pub fn rotate(&mut self, index: &mut Index) -> io::Result<()> {
        let path = self.path(self.segment);
        let data = fs::read(&path)?;
        let mut folded: Vec<(u64, ChatRecord, usize)> = Vec::new();
        for line in data.split_inclusive(|b| *b == b'\n') {
            let (first, r) = decode(line)?;
            if let Some((_, prev, size)) = folded.last_mut() {
                if *size + line.len() <= RECORD_BYTES && merge_delta(prev, &r) {
                    *size += line.len();
                    continue;
                }
            }
            folded.push((first, r, line.len()));
        }
        let mut output = Vec::new();
        let mut positions = Vec::new();
        for (first, r, _) in folded {
            let line = encode_range(first, &r)?;
            positions.push((
                r.seq,
                Position {
                    segment: self.segment,
                    offset: output.len() as u64,
                    len: line.len(),
                },
            ));
            output.extend(line);
        }
        if output.len() < data.len() {
            self.replace(&path, &output)?;
            self.bytes -= (data.len() - output.len()) as u64;
            index.positions.retain(|_, p| p.segment != self.segment);
            index.positions.extend(positions);
        }
        self.checkpoint(index)?;
        self.segment += 1;
        self.offset = 0;
        Ok(())
    }
}

fn merge_delta(prev: &mut ChatRecord, next: &ChatRecord) -> bool {
    if prev.turn != next.turn
        || prev.request != next.request
        || prev.source != next.source
        || prev.model != next.model
        || prev.engine != next.engine
    {
        return false;
    }
    let (
        ChatItem::Assistant {
            batch: left,
            text: a,
            partial: true,
            truncated: false,
            shape: None,
        },
        ChatItem::Assistant {
            batch: right,
            text: b,
            partial: true,
            truncated: false,
            shape: None,
        },
    ) = (&mut prev.item, &next.item)
    else {
        return false;
    };
    if left != right {
        return false;
    }
    a.push_str(b);
    prev.seq = next.seq;
    prev.revision = next.revision;
    prev.timestamp_ms = next.timestamp_ms;
    true
}

impl Drop for Disk {
    fn drop(&mut self) {
        // A concurrently forked child can still hold a copy until exec.
        let _ = self.lock.unlock();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_copied_descriptor_does_not_hold_the_writer_after_shutdown() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("chat");
        let disk = Disk::open(&dir).unwrap();
        let inherited = disk.lock.try_clone().unwrap();
        assert!(Disk::open(&dir).is_err());
        drop(disk);
        let reopened = Disk::open(&dir).unwrap();
        drop(inherited);
        assert!(Disk::open(&dir).is_err());
        drop(reopened);
    }
}
