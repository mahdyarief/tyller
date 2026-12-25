//! The `Workspace` calls, each one request.

use std::io;
use std::path::Path;

use tyller_workspace_core::confined::{ConfinedError, ConfinedOutcome, ConfinedRead};
use tyller_workspace_core::env::WorkspaceEnv;
use tyller_workspace_core::exec::capture::Captured;
use tyller_workspace_core::exec::ExecSpec;
use tyller_workspace_core::grep::{GlobRequest, GlobResponse, GrepRequest, GrepResponse};
use tyller_workspace_core::index::FileIndex;
use tyller_workspace_core::workspace::{
    DirEntry, Meta, ReadOutcome, ReadRequest, Workspace, WriteOutcome,
};

use super::{unexpected, CallError, RemoteWorkspace, MAX_UPLOAD_FILE};
use crate::message::{Call, Reply, WireExecSpec};

macro_rules! expect {
    ($reply:expr, $variant:ident) => {
        match $reply {
            Reply::$variant(value) => Ok(value),
            other => Err(unexpected(&other)),
        }
    };
}

fn unit(reply: Reply) -> io::Result<()> {
    match reply {
        Reply::Unit => Ok(()),
        other => Err(unexpected(&other)),
    }
}

impl Workspace for RemoteWorkspace {
    fn env(&self) -> &WorkspaceEnv {
        &self.env
    }

    fn metadata(&self, path: &str) -> io::Result<Meta> {
        let reply = self.op(Call::Metadata { path: path.into() })?;
        expect!(reply, Meta)
    }

    fn symlink_metadata(&self, path: &str) -> io::Result<Meta> {
        let reply = self.op(Call::SymlinkMetadata { path: path.into() })?;
        expect!(reply, Meta)
    }

    fn canonicalize(&self, path: &str) -> io::Result<String> {
        let reply = self.op(Call::Canonicalize { path: path.into() })?;
        expect!(reply, Path)
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        let reply = self.op(Call::ReadLink { path: path.into() })?;
        expect!(reply, Path)
    }

    fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        let reply = self.op(Call::ReadDir { path: path.into() })?;
        expect!(reply, Entries)
    }

    fn read(&self, path: &str, request: ReadRequest) -> io::Result<ReadOutcome> {
        let reply = self.op(Call::Read {
            path: path.into(),
            request,
        })?;
        expect!(reply, Read)
    }

    fn read_confined(
        &self,
        path: &str,
        request: &ConfinedRead,
    ) -> Result<ConfinedOutcome, ConfinedError> {
        let call = Call::ReadConfined {
            path: path.into(),
            request: request.clone(),
        };
        match self.call(call, self.options.call_timeout, None) {
            Ok(Reply::Confined(outcome)) => Ok(outcome),
            Ok(other) => Err(ConfinedError::Io(unexpected(&other))),
            Err(CallError::Agent(error)) => Err(error.into_confined()),
            Err(CallError::Transport(error)) => Err(ConfinedError::Io(error)),
        }
    }

    fn write_atomic(&self, path: &str, bytes: &[u8]) -> io::Result<WriteOutcome> {
        let call = Call::WriteAtomic {
            path: path.into(),
            bytes: bytes.to_vec(),
        };
        let reply = self.op(call)?;
        expect!(reply, Written)
    }

    fn create_file(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::CreateFile { path: path.into() })?)
    }

    fn create_dir_all(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::CreateDirAll { path: path.into() })?)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        unit(self.op(Call::Rename {
            from: from.into(),
            to: to.into(),
        })?)
    }

    fn replace_file(&self, from: &str, to: &str) -> io::Result<()> {
        unit(self.op(Call::ReplaceFile {
            from: from.into(),
            to: to.into(),
        })?)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::RemoveFile { path: path.into() })?)
    }

    fn remove_dir_all(&self, path: &str) -> io::Result<()> {
        unit(self.op(Call::RemoveDirAll { path: path.into() })?)
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        let reply = self.op(Call::CopyFile {
            from: from.into(),
            to: to.into(),
        })?;
        expect!(reply, Copied)
    }

    /// An upload: staged on the server and published with a no-replace
    /// rename (`upload_item`). Each file crosses in one frame, so files are
    /// capped below the frame limit.
    fn import(
        &self,
        source: &Path,
        dest_dir: &str,
        rename_on_conflict: bool,
    ) -> io::Result<String> {
        tyller_workspace_core::import::upload_item(
            self,
            source,
            dest_dir,
            rename_on_conflict,
            MAX_UPLOAD_FILE,
        )
    }

    fn grep(
        &self,
        request: &GrepRequest,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<GrepResponse, String> {
        // Cancelled before it starts: answered here, as the host would.
        if cancel() {
            return Ok(GrepResponse {
                hits: Vec::new(),
                truncated: false,
                files_scanned: 0,
                cancelled: true,
            });
        }
        let call = Call::Grep {
            request: request.clone(),
        };
        match self.call(call, self.options.walk_timeout, Some(cancel)) {
            Ok(Reply::Grep(response)) => Ok(response),
            Ok(other) => Err(unexpected(&other).to_string()),
            // A search error (`WireError::Message`) keeps its text as is.
            Err(CallError::Agent(error)) => Err(error.into_io().to_string()),
            Err(CallError::Transport(error)) => Err(error.to_string()),
        }
    }

    fn glob(&self, request: &GlobRequest) -> Result<GlobResponse, String> {
        let call = Call::Glob {
            request: request.clone(),
        };
        match self.call(call, self.options.walk_timeout, None) {
            Ok(Reply::Glob(response)) => Ok(response),
            Ok(other) => Err(unexpected(&other).to_string()),
            // A search error (`WireError::Message`) keeps its text as is.
            Err(CallError::Agent(error)) => Err(error.into_io().to_string()),
            Err(CallError::Transport(error)) => Err(error.to_string()),
        }
    }

    /// `None` when cancelled, and also when the listing fails on the way:
    /// the trait has no error to give, and the finder shows no files either
    /// way.
    fn list_files(
        &self,
        root: &str,
        show_hidden: bool,
        max_depth: Option<usize>,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<FileIndex> {
        if cancelled() {
            return None;
        }
        let call = Call::ListFiles {
            root: root.into(),
            show_hidden,
            max_depth: max_depth.map(|depth| depth as u64),
        };
        match self.call(call, self.options.walk_timeout, Some(cancelled)) {
            Ok(Reply::Files(files)) => files,
            _ => None,
        }
    }

    fn exec(&self, spec: ExecSpec) -> io::Result<Captured> {
        let deadline = spec.timeout + self.options.call_timeout;
        let wire = WireExecSpec::try_from(&spec)?;
        let reply = self
            .call(Call::Exec { spec: wire }, deadline, None)
            .map_err(io::Error::from)?;
        expect!(reply, Exec)
    }
}
