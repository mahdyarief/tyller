//! Answers one call.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use tyller_remote_protocol::message::{Browse, Call, Reply, WireError};
use tyller_workspace_core::confined::ConfinedRead;
use tyller_workspace_core::exec::ExecSpec;
use tyller_workspace_core::workspace::{EntryKind, Workspace};

use crate::roots::{Refusal, Roots};

/// Runs one call after checking every path it names against the roots.
pub(super) fn handle(
    ws: &dyn Workspace,
    roots: &Roots,
    home: Option<&str>,
    call: Call,
    cancel: &AtomicBool,
) -> Result<Reply, WireError> {
    let io = |e: io::Error| WireError::from_io(&e);
    let refused = |r: Refusal| WireError::Protocol(r.to_string());
    let follow = |path: &str| roots.follow(ws, path).map_err(refused);
    let entry = |path: &str| roots.entry(ws, path).map_err(refused);
    // Written through: the entry and where it leads must both be inside.
    let write = |path: &str| entry(path).and_then(|()| follow(path));

    match call {
        Call::SetRoots { .. } => Err(WireError::Protocol("SetRoots runs in order".into())),
        Call::SetWatch { .. } => Err(WireError::Protocol("SetWatch runs in order".into())),
        Call::PtyOpen { .. } => Err(WireError::Protocol("PtyOpen runs in order".into())),
        Call::HostList => Err(WireError::Protocol("HostList runs in order".into())),
        Call::PtyAttach { .. } => Err(WireError::Protocol("PtyAttach runs in order".into())),
        Call::PtyAttachDetached { .. } => Err(WireError::Protocol(
            "PtyAttachDetached runs in order".into(),
        )),
        Call::PtyClaimSize { .. } => Err(WireError::Protocol("PtyClaimSize runs in order".into())),
        Call::PtyCloseDetached { .. } => {
            Err(WireError::Protocol("PtyCloseDetached runs in order".into()))
        }
        #[cfg(unix)]
        Call::ListShells => {
            let mut shells = Vec::new();
            {
                use std::os::unix::fs::PermissionsExt;
                for path in [
                    "/bin/bash",
                    "/bin/zsh",
                    "/usr/bin/fish",
                    "/bin/sh",
                    "/usr/bin/zsh",
                    "/usr/local/bin/fish",
                    "/usr/bin/nu",
                ] {
                    if std::fs::metadata(path)
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    {
                        shells.push(path.to_string());
                    }
                }
            }
            Ok(Reply::Shells(shells))
        }
        #[cfg(not(unix))]
        Call::ListShells => Ok(Reply::Shells(Vec::<String>::new())),
        Call::Home => match home {
            Some(home) => ws.canonicalize(home).map(Reply::Path).map_err(io),
            None => Err(io(io::Error::new(
                io::ErrorKind::NotFound,
                "the server has no home directory ($HOME is not set)",
            ))),
        },
        Call::BrowseDirs { path } => browse(ws, &path).map(Reply::Browse).map_err(io),
        Call::Metadata { path } => {
            follow(&path)?;
            ws.metadata(&path).map(Reply::Meta).map_err(io)
        }
        Call::SymlinkMetadata { path } => {
            entry(&path)?;
            ws.symlink_metadata(&path).map(Reply::Meta).map_err(io)
        }
        Call::Canonicalize { path } => {
            follow(&path)?;
            ws.canonicalize(&path).map(Reply::Path).map_err(io)
        }
        Call::ReadLink { path } => {
            entry(&path)?;
            ws.read_link(&path).map(Reply::Path).map_err(io)
        }
        Call::ReadDir { path } => {
            follow(&path)?;
            ws.read_dir(&path).map(Reply::Entries).map_err(io)
        }
        Call::Read { path, request } => {
            follow(&path)?;
            ws.read(&path, request).map(Reply::Read).map_err(io)
        }
        Call::ReadConfined { path, request } => {
            follow(&path)?;
            for root in &request.roots {
                follow(&root.path)?;
            }
            read_confined(ws, &path, &request)
        }
        Call::WriteAtomic { path, bytes } => {
            write(&path)?;
            ws.write_atomic(&path, &bytes)
                .map(Reply::Written)
                .map_err(io)
        }
        Call::CreateFile { path } => {
            write(&path)?;
            ws.create_file(&path).map(|()| Reply::Unit).map_err(io)
        }
        Call::CreateDirAll { path } => {
            follow(&path)?;
            ws.create_dir_all(&path).map(|()| Reply::Unit).map_err(io)
        }
        Call::Rename { from, to } => {
            entry(&from)?;
            entry(&to)?;
            ws.rename(&from, &to).map(|()| Reply::Unit).map_err(io)
        }
        Call::ReplaceFile { from, to } => {
            entry(&from)?;
            entry(&to)?;
            ws.replace_file(&from, &to)
                .map(|()| Reply::Unit)
                .map_err(io)
        }
        Call::RemoveFile { path } => {
            entry(&path)?;
            ws.remove_file(&path).map(|()| Reply::Unit).map_err(io)
        }
        Call::RemoveDirAll { path } => {
            entry(&path)?;
            ws.remove_dir_all(&path).map(|()| Reply::Unit).map_err(io)
        }
        Call::CopyFile { from, to } => {
            follow(&from)?;
            write(&to)?;
            ws.copy_file(&from, &to).map(Reply::Copied).map_err(io)
        }
        // The walks do not follow links, so the root is the only path to check.
        Call::Grep { request } => {
            follow(&request.root)?;
            let cancelled = || cancel.load(Ordering::Relaxed);
            ws.grep(&request, &cancelled)
                .map(Reply::Grep)
                .map_err(WireError::Message)
        }
        Call::Glob { request } => {
            follow(&request.root)?;
            ws.glob(&request)
                .map(Reply::Glob)
                .map_err(WireError::Message)
        }
        Call::ListFiles {
            root,
            show_hidden,
            max_depth,
        } => {
            follow(&root)?;
            let depth = max_depth.map(|d| usize::try_from(d).unwrap_or(usize::MAX));
            let cancelled = || cancel.load(Ordering::Relaxed);
            Ok(Reply::Files(ws.list_files(
                &root,
                show_hidden,
                depth,
                &cancelled,
            )))
        }
        // The program runs with the SSH user's rights, as a shell would; what
        // is confined is where it starts.
        Call::Exec { spec } => {
            let mut spec = ExecSpec::from(spec);
            match &spec.cwd {
                Some(cwd) => follow(cwd)?,
                None => {
                    let first = roots.first().ok_or_else(|| refused(Refusal::NoRoots))?;
                    spec.cwd = Some(first.to_string());
                }
            }
            ws.exec(spec).map(Reply::Exec).map_err(io)
        }
    }
}

/// Where a terminal starts: `cwd` when it is inside the roots, else the
/// first root.
pub(super) fn pty_cwd(
    ws: &dyn Workspace,
    roots: &Roots,
    cwd: Option<&str>,
) -> Result<String, WireError> {
    let refused = |r: Refusal| WireError::Protocol(r.to_string());
    match cwd {
        Some(cwd) => {
            roots.follow(ws, cwd).map_err(refused)?;
            Ok(cwd.to_string())
        }
        None => roots
            .first()
            .map(str::to_string)
            .ok_or_else(|| refused(Refusal::NoRoots)),
    }
}

/// `path`'s canonical spelling and its subdirectories (links to directories
/// included), sorted. Names only: nothing about files.
fn browse(ws: &dyn Workspace, path: &str) -> io::Result<Browse> {
    let path = ws.canonicalize(path)?;
    if ws.metadata(&path)?.kind != EntryKind::Dir {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{path} is not a directory"),
        ));
    }
    let child = |name: &str| {
        if path.ends_with('/') {
            format!("{path}{name}")
        } else {
            format!("{path}/{name}")
        }
    };
    let mut dirs: Vec<String> = ws
        .read_dir(&path)?
        .into_iter()
        .filter(|entry| match entry.kind {
            EntryKind::Dir => true,
            EntryKind::Symlink => ws
                .metadata(&child(&entry.name))
                .is_ok_and(|meta| meta.kind == EntryKind::Dir),
            _ => false,
        })
        .map(|entry| entry.name)
        .collect();
    dirs.sort();
    Ok(Browse { path, dirs })
}

fn read_confined(
    ws: &dyn Workspace,
    path: &str,
    request: &ConfinedRead,
) -> Result<Reply, WireError> {
    ws.read_confined(path, request)
        .map(Reply::Confined)
        .map_err(|e| WireError::from(&e))
}
