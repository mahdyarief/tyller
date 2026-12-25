//! The zip walker.

use super::*;

// ── the zip walker ─────────────────────────────────────────────────────

/// Already-compressed types are stored, so the host does not burn CPU.
const STORED_EXTENSIONS: &[&str] = &[
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "png", "jpg", "jpeg", "gif", "webp", "mp4",
    "mov", "webm", "mp3", "m4a", "pdf", "docx", "xlsx",
];

fn compression_for(name: &str) -> CompressionMethod {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension {
        Some(extension) if STORED_EXTENSIONS.contains(&extension.as_str()) => {
            CompressionMethod::Stored
        }
        _ => CompressionMethod::Deflated,
    }
}

fn join_workspace(parent: &str, name: &str) -> String {
    if parent.ends_with('/') || parent.ends_with('\\') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn zip_entry_name(prefix: &str, relative: &str) -> String {
    if prefix.is_empty() {
        relative.to_string()
    } else if relative.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{relative}")
    }
}

fn confine_for(source: &ZipSource) -> Confine {
    Confine {
        path: source.path.clone(),
        subtree: source.dir,
    }
}

fn read_slice(
    ws: &dyn Workspace,
    path: &str,
    confine: &Confine,
    offset: u64,
    limit: usize,
) -> Result<tyller_workspace_core::confined::ConfinedOutcome, String> {
    ws.read_confined(
        path,
        &ConfinedRead {
            roots: vec![confine.clone()],
            secret_policy: true,
            offset,
            limit: limit as u64,
        },
    )
    .map_err(|error| error.to_string())
}

struct Walk<'a> {
    ws: &'a dyn Workspace,
    errors: Vec<String>,
    entries: usize,
    stopped: bool,
}

impl<'a> Walk<'a> {
    fn note(&mut self, message: String) {
        self.errors.push(message);
    }

    fn walk_source<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
    ) -> io::Result<()> {
        if !source.dir {
            let name = zip_entry_name("", &source.prefix);
            self.add_file(zip, source, &name, &source.path)?;
            return Ok(());
        }
        // A selection's folder keeps its own name as a folder entry.
        if !source.prefix.is_empty() {
            zip.add_directory(&source.prefix, SimpleFileOptions::default())?;
        }
        self.walk_dir(zip, source, &source.path, "")
    }

    fn walk_dir<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
        dir: &str,
        relative: &str,
    ) -> io::Result<()> {
        if self.stopped {
            return Ok(());
        }
        let mut listing = match self.ws.read_dir(dir) {
            Ok(listing) => listing,
            Err(error) => {
                self.note(format!(
                    "could not list {}: {error}",
                    zip_entry_name(&source.prefix, relative)
                ));
                return Ok(());
            }
        };
        listing.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in listing {
            if self.stopped {
                return Ok(());
            }
            let path = join_workspace(dir, &entry.name);
            let child_relative = if relative.is_empty() {
                entry.name.clone()
            } else {
                format!("{relative}/{}", entry.name)
            };
            let name = zip_entry_name(&source.prefix, &child_relative);
            match entry.kind {
                // D4: a symlink is skipped, never followed, so a link out of
                // the folder cannot leak anything.
                EntryKind::Symlink => continue,
                EntryKind::Other => continue,
                EntryKind::Dir => {
                    if self.entries >= MAX_ZIP_ENTRIES {
                        self.note(format!(
                            "stopped at {MAX_ZIP_ENTRIES} entries; the rest of the folder is not in this zip"
                        ));
                        self.stopped = true;
                        return Ok(());
                    }
                    self.entries += 1;
                    zip.add_directory(&name, SimpleFileOptions::default())?;
                    self.walk_dir(zip, source, &path, &child_relative)?;
                }
                EntryKind::File => {
                    self.add_file(zip, source, &name, &path)?;
                }
            }
        }
        Ok(())
    }

    fn add_file<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
        name: &str,
        path: &str,
    ) -> io::Result<()> {
        if self.entries >= MAX_ZIP_ENTRIES {
            self.note(format!(
                "stopped at {MAX_ZIP_ENTRIES} entries; the rest of the folder is not in this zip"
            ));
            self.stopped = true;
            return Ok(());
        }
        if let Err(error) = readable_in_workspace(path, self.ws.env()) {
            self.note(format!("skipped {name}: {error}"));
            return Ok(());
        }
        let confine = confine_for(source);
        let declared = self.ws.metadata(path).map(|meta| meta.len).unwrap_or(0);
        // Open and read the first slice before declaring the entry, so an
        // unreadable file leaves no empty placeholder in the archive.
        let first = match read_slice(self.ws, path, &confine, 0, STREAM_CHUNK_BYTES) {
            Ok(read) => read,
            Err(error) => {
                self.note(format!("skipped {name}: {error}"));
                return Ok(());
            }
        };
        self.entries += 1;
        let options = SimpleFileOptions::default()
            .compression_method(compression_for(name))
            // Over 4 GiB needs Zip64; unknown-size streams use descriptors.
            .large_file(first.size >= u32::MAX as u64);
        zip.start_file(name, options)?;
        let mut offset = 0u64;
        let size = first.size;
        let mut bytes = first.bytes;
        let mut changed = size != declared;
        loop {
            let take = bytes.len().min(STREAM_CHUNK_BYTES);
            zip.write_all(&bytes[..take])?;
            offset += take as u64;
            if take < STREAM_CHUNK_BYTES || offset >= size {
                break;
            }
            match read_slice(self.ws, path, &confine, offset, STREAM_CHUNK_BYTES) {
                Ok(read) => {
                    if read.size != size {
                        changed = true;
                    }
                    bytes = read.bytes;
                    if bytes.is_empty() {
                        break;
                    }
                }
                Err(error) => {
                    self.note(format!("{name} ended early: {error}"));
                    break;
                }
            }
        }
        if changed {
            self.note(format!("{name} changed while it was zipped"));
        }
        Ok(())
    }
}

/// Writes the archive for `sources` into `sink`, streaming (data descriptors,
/// Zip64 when needed) and bounded by the sink's backpressure. A file that
/// cannot be read is listed in a final `_errors.txt` instead of failing the
/// whole archive; a dropped receiver ends the walk at its next write.
pub fn write_zip<W: Write>(ws: &dyn Workspace, sources: &[ZipSource], sink: W) -> io::Result<()> {
    let mut zip = ZipWriter::new_stream(sink).set_auto_large_file();
    let mut walk = Walk {
        ws,
        errors: Vec::new(),
        entries: 0,
        stopped: false,
    };
    for source in sources {
        if walk.stopped {
            break;
        }
        walk.walk_source(&mut zip, source)?;
    }
    if !walk.errors.is_empty() {
        let mut report = walk.errors.join("\n");
        report.push('\n');
        zip.start_file("_errors.txt", SimpleFileOptions::default())?;
        zip.write_all(report.as_bytes())?;
    }
    zip.finish()?;
    Ok(())
}
