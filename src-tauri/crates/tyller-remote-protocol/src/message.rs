//! What travels inside a frame: one `Envelope` per frame, MessagePack-encoded.
//!
//! `Call` carries one variant per `Workspace` operation, and `Reply` the
//! matching result. Core types cross as they are; the few that cannot
//! (`ExecSpec` holds `OsString`s and a `Duration`, errors hold `io::Error`)
//! have a wire form here.

mod codec;
mod exec;

use std::io;
#[cfg(test)]
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::handshake::Hello;
use tyller_workspace_core::confined::{ConfinedError, ConfinedOutcome, ConfinedRead};
use tyller_workspace_core::exec::capture::Captured;
#[cfg(test)]
use tyller_workspace_core::exec::capture::Limits;
#[cfg(test)]
use tyller_workspace_core::exec::ExecSpec;
use tyller_workspace_core::grep::{GlobRequest, GlobResponse, GrepRequest, GrepResponse};
use tyller_workspace_core::index::FileIndex;
use tyller_workspace_core::workspace::{DirEntry, Meta, ReadOutcome, ReadRequest, WriteOutcome};

pub use codec::{decode, encode, CodecError};
pub use exec::WireExecSpec;

/// Matches a `Response` (and a `Cancel`) to its `Request`.
pub type CallId = u64;

/// Names a terminal for its whole life; the client picks it (unique among
/// its open ones) before `PtyOpen`, so data can be routed from the first
/// byte.
pub type PtyId = u64;

/// What the agent reads from a terminal before it waits for `PtyCredit`:
/// bytes sent and not yet credited back. Bounds what one flooding terminal
/// holds in the stream ahead of file replies.
pub const PTY_WINDOW: u64 = 1024 * 1024;

/// The most a `PtyData` carries.
pub const PTY_CHUNK: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Envelope {
    /// Each side's first message; see `handshake`.
    Hello(Hello),
    Request {
        id: CallId,
        call: Call,
    },
    Response {
        id: CallId,
        result: Result<Reply, WireError>,
    },
    /// Asks the agent to stop working on a request; it still answers it.
    Cancel {
        id: CallId,
    },
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    /// From the agent, unasked: watched directories whose listing changed
    /// and watched files whose stamp moved (debounced), as `SetWatch` named
    /// them in canonical form.
    Changed {
        paths: Vec<String>,
    },
    /// To the agent, unanswered (an unknown id is ignored: the terminal may
    /// have just ended): keystrokes, in order.
    PtyWrite {
        id: PtyId,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    PtyResize {
        id: PtyId,
        cols: u16,
        rows: u16,
    },
    /// Ends the terminal (its process is killed); a `PtyExit` follows.
    PtyClose {
        id: PtyId,
    },
    /// The client consumed `bytes` of the terminal's output; see `PTY_WINDOW`.
    PtyCredit {
        id: PtyId,
        bytes: u64,
    },
    /// From the agent: the terminal's output, at most `PTY_CHUNK` bytes.
    /// `seq` is the replay log's sequence after this chunk, so an attach can
    /// resume exactly where a snapshot stopped.
    PtyData {
        id: PtyId,
        #[serde(default)]
        seq: u64,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    /// From the agent, after the last `PtyData`: the terminal ended. `code`
    /// is the process's exit code when it has one; `reason` says why when it
    /// did not end by itself.
    PtyExit {
        id: PtyId,
        code: Option<u32>,
        reason: Option<String>,
    },
    /// To the host, unanswered: this client stops expecting frames for the
    /// terminal. The shell keeps running with nobody attached.
    PtyDetach {
        id: PtyId,
    },
    /// From the host: the terminal's title, cwd or agent changed. Sent only
    /// when one of them did, at most once per coalescing window.
    PtyFacts {
        id: PtyId,
        facts: PtyFacts,
    },
}

/// How a terminal on the server starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySpec {
    /// Where it starts (inside the roots); `None` is the first root.
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    /// A program and its arguments. `None` is the user's login shell, with
    /// Tyller's shell integration when the agent has it for that shell.
    pub command: Option<Vec<String>>,
    /// Variables set on top of the agent's environment.
    pub env: Vec<(String, String)>,
    /// Command blocks (`TYLLER_BLOCKS`), as the app sets them locally.
    pub blocks: bool,
}

/// One retained event of a terminal's replay log, as `PtyAttach` returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PtyEvent {
    Output {
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
}

/// A terminal as the host lists it. `clients` is 0 while its output fills the
/// replay log with nobody watching.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyInfo {
    pub id: PtyId,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// `claude`, `codex`, … as the hook protocol spells it.
    pub agent: Option<String>,
    /// Present when the shell ended; `code` is `None` when the host cannot
    /// know it (a child handed over in Phase 7, or a killed terminal).
    pub exit: Option<PtyExitInfo>,
    pub clients: u32,
    pub started_ms: u64,
}

/// What a client applies to a fresh model on attach: the retained events, the
/// sequence live data continues at, and the terminal's state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySnapshot {
    pub id: PtyId,
    /// Sequence after the last retained event; live `PtyData` continues there.
    pub sequence: u64,
    pub cols: u16,
    pub rows: u16,
    /// Older output was evicted; this is the newest window only.
    pub truncated: bool,
    pub events: Vec<PtyEvent>,
    pub facts: PtyFacts,
    /// An exited shell: the stream is over, no `PtyExit` will follow.
    pub exit: Option<PtyExitInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyFacts {
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtyExitInfo {
    /// `None` when the host cannot know it.
    pub code: Option<i32>,
    pub at_ms: u64,
    pub reason: Option<String>,
}

/// The answer to `PtyClaimSize` and to a resize: the size in effect, and
/// whether this client's request was the one applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySizeReply {
    pub cols: u16,
    pub rows: u16,
    pub applied: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Call {
    /// The directories this session may touch; every later path is checked
    /// against them on the agent.
    SetRoots {
        roots: Vec<String>,
    },
    Metadata {
        path: String,
    },
    SymlinkMetadata {
        path: String,
    },
    Canonicalize {
        path: String,
    },
    ReadLink {
        path: String,
    },
    ReadDir {
        path: String,
    },
    Read {
        path: String,
        request: ReadRequest,
    },
    ReadConfined {
        path: String,
        request: ConfinedRead,
    },
    WriteAtomic {
        path: String,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    CreateFile {
        path: String,
    },
    CreateDirAll {
        path: String,
    },
    Rename {
        from: String,
        to: String,
    },
    ReplaceFile {
        from: String,
        to: String,
    },
    RemoveFile {
        path: String,
    },
    RemoveDirAll {
        path: String,
    },
    CopyFile {
        from: String,
        to: String,
    },
    Grep {
        request: GrepRequest,
    },
    Glob {
        request: GlobRequest,
    },
    ListFiles {
        root: String,
        show_hidden: bool,
        max_depth: Option<u64>,
    },
    Exec {
        spec: WireExecSpec,
    },
    /// The agent user's home directory, canonical. Outside the roots: it is
    /// where a folder picker starts.
    Home,
    /// A directory's canonical path and the names of its subdirectories,
    /// outside the roots, as a folder dialog shows them: no file names, no
    /// contents. What a remote folder is picked (and authorized) with.
    BrowseDirs {
        path: String,
    },
    /// Replaces the whole watched set: directories (inside the roots) and
    /// files (whose parent is inside them). Empty stops watching. Changes
    /// arrive as `Envelope::Changed`.
    SetWatch {
        dirs: Vec<String>,
        files: Vec<String>,
    },
    /// Starts a terminal; answered with `Reply::PtyOpened`, then its output
    /// arrives as `Envelope::PtyData` and its end as `Envelope::PtyExit`.
    PtyOpen {
        id: PtyId,
        spec: PtySpec,
    },
    /// The host's terminals, running and exited, for a client starting up or
    /// offering the user a detached shell.
    HostList,
    /// Starts the live stream for a terminal from `after_seq` (0: everything
    /// the host still holds), answered with `Reply::PtySnapshot` before any
    /// `PtyData` for it.
    PtyAttach {
        id: PtyId,
        #[serde(default)]
        after_seq: u64,
    },
    /// Atomically claims an unattached session before returning its replay.
    PtyAttachDetached {
        id: PtyId,
        started_ms: u64,
        instance: String,
        #[serde(default)]
        after_seq: u64,
    },
    /// Shows this size, and makes this client the terminal's size controller.
    PtyClaimSize {
        id: PtyId,
        cols: u16,
        rows: u16,
    },
    /// Atomically closes only the exact host session when no client is
    /// attached. The host instance prevents reuse across host restarts.
    PtyCloseDetached {
        id: PtyId,
        started_ms: u64,
        instance: String,
    },
    ListShells,
}

/// What `BrowseDirs` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Browse {
    pub path: String,
    /// Sorted; links to directories included, hidden ones too.
    pub dirs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Unit,
    Meta(Meta),
    Path(String),
    Entries(Vec<DirEntry>),
    Read(ReadOutcome),
    Confined(ConfinedOutcome),
    Written(WriteOutcome),
    Copied(u64),
    Grep(GrepResponse),
    Glob(GlobResponse),
    /// `None` when the walk was cancelled.
    Files(Option<FileIndex>),
    Exec(Captured),
    Browse(Browse),
    /// The program a terminal runs (the shell's path for a login shell), and
    /// the id the host gave it (`None` from a peer whose clients pick ids
    /// themselves, protocol 4 and earlier).
    PtyOpened {
        program: String,
        #[serde(default)]
        id: Option<PtyId>,
    },
    HostPtys(Vec<PtyInfo>),
    PtySnapshot(PtySnapshot),
    PtySize(PtySizeReply),
    Shells(Vec<String>),
}

/// An error from the agent, rebuilt on the client as the same kind of error
/// with the same text, so callers keep producing today's messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireError {
    Io {
        kind: WireErrorKind,
        message: String,
    },
    Confined(WireConfinedError),
    /// Search engines report errors as text (`Result<_, String>`).
    Message(String),
    /// The request itself was wrong: before the handshake, outside the roots
    /// it may touch, or not understood.
    Protocol(String),
}

impl WireError {
    pub fn from_io(error: &io::Error) -> Self {
        Self::Io {
            kind: WireErrorKind::of(error.kind()),
            message: error.to_string(),
        }
    }

    /// The `io::Error` a caller of the `Workspace` trait sees.
    pub fn into_io(self) -> io::Error {
        match self {
            Self::Io { kind, message } => io::Error::new(kind.to_io(), message),
            Self::Confined(error) => {
                io::Error::new(io::ErrorKind::PermissionDenied, error.to_string())
            }
            Self::Message(message) => io::Error::other(message),
            Self::Protocol(message) => io::Error::new(io::ErrorKind::PermissionDenied, message),
        }
    }
}

impl From<&ConfinedError> for WireError {
    fn from(error: &ConfinedError) -> Self {
        match error {
            ConfinedError::Io(error) => Self::from_io(error),
            ConfinedError::NotAFile => Self::Confined(WireConfinedError::NotAFile),
            ConfinedError::Inexact => Self::Confined(WireConfinedError::Inexact),
            ConfinedError::Outside => Self::Confined(WireConfinedError::Outside),
            ConfinedError::Refused(why) => Self::Confined(WireConfinedError::Refused(why.clone())),
        }
    }
}

impl WireError {
    /// The `ConfinedError` a caller of `read_confined` sees.
    pub fn into_confined(self) -> ConfinedError {
        match self {
            Self::Confined(WireConfinedError::NotAFile) => ConfinedError::NotAFile,
            Self::Confined(WireConfinedError::Inexact) => ConfinedError::Inexact,
            Self::Confined(WireConfinedError::Outside) => ConfinedError::Outside,
            Self::Confined(WireConfinedError::Refused(why)) => ConfinedError::Refused(why),
            // A path outside the session's roots is outside every root.
            Self::Protocol(_) => ConfinedError::Outside,
            other => ConfinedError::Io(other.into_io()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WireConfinedError {
    NotAFile,
    Inexact,
    Outside,
    Refused(String),
}

impl std::fmt::Display for WireConfinedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAFile => f.write_str("not a regular file"),
            Self::Inexact => f.write_str("path cannot be represented exactly"),
            Self::Outside => f.write_str("outside the allowed roots"),
            Self::Refused(why) => f.write_str(why),
        }
    }
}

macro_rules! error_kinds {
    ($($kind:ident),* $(,)?) => {
        /// `io::ErrorKind` by name, so both ends agree whatever their Rust
        /// version; a kind this side does not know arrives as `Other`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum WireErrorKind {
            $($kind,)*
            #[serde(other)]
            Other,
        }

        impl WireErrorKind {
            pub fn of(kind: io::ErrorKind) -> Self {
                match kind {
                    $(io::ErrorKind::$kind => Self::$kind,)*
                    _ => Self::Other,
                }
            }

            pub fn to_io(self) -> io::ErrorKind {
                match self {
                    $(Self::$kind => io::ErrorKind::$kind,)*
                    Self::Other => io::ErrorKind::Other,
                }
            }
        }

        #[cfg(test)]
        const ALL_KINDS: &[io::ErrorKind] = &[$(io::ErrorKind::$kind,)*];
    };
}

error_kinds!(
    NotFound,
    PermissionDenied,
    ConnectionRefused,
    ConnectionReset,
    ConnectionAborted,
    NotConnected,
    AddrInUse,
    BrokenPipe,
    AlreadyExists,
    WouldBlock,
    NotADirectory,
    IsADirectory,
    DirectoryNotEmpty,
    ReadOnlyFilesystem,
    StaleNetworkFileHandle,
    InvalidInput,
    InvalidData,
    TimedOut,
    WriteZero,
    StorageFull,
    FileTooLarge,
    ResourceBusy,
    Deadlock,
    CrossesDevices,
    TooManyLinks,
    InvalidFilename,
    ArgumentListTooLong,
    Interrupted,
    Unsupported,
    UnexpectedEof,
    OutOfMemory,
);

#[cfg(test)]
mod tests;
