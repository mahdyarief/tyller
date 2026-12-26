use serde::{Deserialize, Serialize};
use std::io;
use tyller_workspace_core::confined::ConfinedError;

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
        pub(super) const ALL_KINDS: &[io::ErrorKind] = &[$(io::ErrorKind::$kind,)*];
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
