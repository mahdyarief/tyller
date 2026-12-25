//! Shared Phase 1 domain types: checked durable-pane identity, targets,
//! stamps, projections, and the typed lifecycle error.
//!
//! Wire-identical to the fallback definitions in
//! `src/modules/pty/reconcile.rs` (D worker) so the integrator can swap
//! that fallback for re-exports from here without a wire change. All DTO
//! fields are camelCase; opaque ids are transparent nonempty strings.

use serde::{Deserialize, Serialize};
use specta::Type;

use super::SpaceId;

macro_rules! opaque_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, LifecycleError> {
                let value = value.into();
                if value.is_empty() {
                    return Err(LifecycleError::invalid("empty identifier"));
                }
                Ok(Self(value))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

opaque_id!(DurableSpaceId, "Stable durable space id (wraps `SpaceId`).");
opaque_id!(
    PaneId,
    "Stable per-leaf pane id, preserved across tab moves."
);
opaque_id!(SessionId, "Logical shell id; a new shell gets a fresh one.");
opaque_id!(PtyInstanceId, "Host or local process generation.");
opaque_id!(HostId, "Profile-scoped endpoint identity.");
opaque_id!(ViewId, "Server-issued per document attachment.");
opaque_id!(BootId, "Workspace process epoch.");

impl DurableSpaceId {
    pub fn from_space_id(id: &SpaceId) -> Self {
        Self(id.clone())
    }
}

/// Checked app PTY id (u32). Serializes as a JSON number.
pub type PtyId = u32;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PaneKey {
    pub space_id: DurableSpaceId,
    pub pane_id: PaneId,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub pane: PaneKey,
    pub host_id: HostId,
    pub session_id: SessionId,
    pub pty_instance: PtyInstanceId,
    pub pty_id: PtyId,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub target: Target,
    pub view_id: ViewId,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub boot_id: BootId,
    /// Canonical decimal u64 string, starts at "0", never wraps.
    pub rev: String,
}

impl Stamp {
    pub fn new(boot_id: BootId) -> Self {
        Self {
            boot_id,
            rev: "0".to_owned(),
        }
    }

    pub fn parse_rev(&self) -> Result<u64, LifecycleError> {
        let rev: u64 = self
            .rev
            .parse()
            .map_err(|_| LifecycleError::invalid("stamp rev is not a canonical u64"))?;
        if rev.to_string() != self.rev {
            return Err(LifecycleError::invalid("stamp rev is not canonical"));
        }
        Ok(rev)
    }

    pub fn bumped(&self) -> Result<Self, LifecycleError> {
        let next = self
            .parse_rev()?
            .checked_add(1)
            .ok_or_else(|| LifecycleError::invalid("stamp rev overflow"))?;
        Ok(Self {
            boot_id: self.boot_id.clone(),
            rev: next.to_string(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PaneStatus {
    New,
    Available,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PaneProjection {
    pub pane: PaneKey,
    pub tab_id: u32,
    pub leaf_id: u32,
    pub target: Option<Target>,
    pub status: PaneStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleError {
    #[serde(rename = "code")]
    pub code: LifecycleCode,
    pub message: String,
    /// Set only for `revisionConflict`.
    pub current: Option<Stamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LifecycleCode {
    RevisionConflict,
    InvalidStore,
    UnsupportedVersion,
    Io,
    Forbidden,
    Disconnected,
    StaleInstance,
    UnknownView,
    Unsupported,
    ProtocolMismatch,
}

impl LifecycleError {
    pub fn new(code: LifecycleCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            current: None,
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::InvalidStore, message)
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::Io, message)
    }
    pub fn unsupported_version(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::UnsupportedVersion, message)
    }
    pub fn conflict(current: Stamp) -> Self {
        Self {
            code: LifecycleCode::RevisionConflict,
            message: "workspace revision conflict".into(),
            current: Some(current),
        }
    }
    pub fn disconnected(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::Disconnected, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::Forbidden, message)
    }
    pub fn stale(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::StaleInstance, message)
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(LifecycleCode::Unsupported, message)
    }
}

impl std::fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.code_name(), self.message)
    }
}

impl LifecycleCode {
    pub fn code_name(&self) -> &'static str {
        match self {
            Self::RevisionConflict => "revisionConflict",
            Self::InvalidStore => "invalidStore",
            Self::UnsupportedVersion => "unsupportedVersion",
            Self::Io => "io",
            Self::Forbidden => "forbidden",
            Self::Disconnected => "disconnected",
            Self::StaleInstance => "staleInstance",
            Self::UnknownView => "unknownView",
            Self::Unsupported => "unsupported",
            Self::ProtocolMismatch => "protocolMismatch",
        }
    }
}
