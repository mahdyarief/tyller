pub mod cards;
pub mod groups;
mod windows;
pub mod close;
pub mod identity;
pub mod pane;
pub mod persistence;
mod apply;
mod command;
mod ids;
mod paths;
mod spaces;
mod tab;
mod tabs;

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use specta::Type;

pub use identity::{
    Attachment, BootId, DurableSpaceId, HostId, LifecycleCode, LifecycleError, PaneId, PaneKey,
    PaneProjection, PaneStatus, PtyId, PtyInstanceId, SessionId, Stamp, Target, ViewId,
};
pub use pane::{AgentSessionRef, PaneNode, TerminalTab};

pub use command::{OpenTab, Step, TabEdge, WorkspaceCommand};
pub(crate) use tab::basename;
use paths::normalize_path;
use spaces::{validate_name, validate_time};
use tab::title_from_url;

pub type SpaceId = String;
pub type TabId = u32;
pub type LeafId = u32;
pub const DEFAULT_SPACE_ID: &str = "default";

pub use tyller_workspace_core::env::{SshHost, WorkspaceEnv};

/// React stores `returnTo` as a plain window-label string (a remote
/// space remembers which local window it returns to). Anything else is
/// preserved opaquely in the retained document instead of being typed.

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Orchestration {
    pub enabled: bool,
    pub revision: u32,
    pub activation_epoch: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMeta {
    pub id: SpaceId,
    pub name: String,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub env: WorkspaceEnv,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_window_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestration: Option<Orchestration>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: TabId,
    pub title: String,
    pub cold: bool,
    #[serde(flatten)]
    pub kind: TabKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum TabKind {
    Terminal(TerminalTab),
    Editor {
        path: String,
        dirty: bool,
        preview: bool,
        override_language: Option<String>,
    },
    Preview {
        url: String,
    },
    Markdown {
        path: String,
        override_language: Option<String>,
    },
    GitDiff {
        path: String,
        repo_root: String,
        mode: GitDiffMode,
        original_path: Option<String>,
        preview: bool,
    },
    GitHistory {
        repo_root: String,
    },
    /// What the agents changed in one repository.
    Review {
        repo_root: String,
    },
    GitCommitFile {
        repo_root: String,
        sha: String,
        short_sha: String,
        subject: String,
        path: String,
        original_path: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum GitDiffMode {
    #[serde(rename = "-")]
    Worktree,
    #[serde(rename = "+")]
    Staged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceError {
    UnknownSpace,
    UnknownTab,
    WrongTabKind,
    InvalidValue,
    IdExhausted,
    LastTab,
    LastSpace,
    StaleClosePlan,
    DirtyEditors,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetainedDocument {
    pub(crate) root_unknown: std::collections::BTreeMap<String, serde_json::Value>,
    pub(crate) active_id_by_window: Option<serde_json::Value>,
    pub(crate) orphan_states: std::collections::BTreeMap<String, serde_json::Value>,
    pub(crate) space_extras:
        std::collections::HashMap<String, serde_json::Map<String, serde_json::Value>>,
    pub(crate) raw_env: std::collections::HashMap<String, serde_json::Value>,
    pub(crate) tab_extras:
        std::collections::HashMap<TabId, serde_json::Map<String, serde_json::Value>>,
    pub(crate) leaf_extras:
        std::collections::HashMap<String, serde_json::Map<String, serde_json::Value>>,
    pub(crate) split_extras:
        std::collections::HashMap<String, serde_json::Map<String, serde_json::Value>>,
    pub(crate) state_extras:
        std::collections::HashMap<String, serde_json::Map<String, serde_json::Value>>,
    pub(crate) unknown_tabs: std::collections::HashMap<String, Vec<serde_json::Value>>,
    pub(crate) shell_by_tab: std::collections::HashMap<String, String>,
    pub(crate) original_bytes: Option<Vec<u8>>,
    pub(crate) needs_migration: bool,
}

impl RetainedDocument {
    pub fn is_canonical(&self) -> bool {
        !self.needs_migration
    }

    pub fn is_remote_preserved(&self, space_id: &str) -> bool {
        self.raw_env.contains_key(space_id)
    }

    pub fn is_remote_preserved_space(&self, space_id: &str, env: &WorkspaceEnv) -> bool {
        self.is_remote_preserved(space_id) || env.is_ssh()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workspace {
    pub(crate) spaces: Vec<Space>,
    pub(crate) active_id: Option<SpaceId>,
    pub(crate) space_mru: Vec<SpaceId>,
    // Retained flat-document extensions from the last load, keyed by durable
    // identity (root keys, `state:<spaceId>` keys, per-space/per-tab/per-leaf
    // opaque objects). `save_workspace` starts from these so unknown fields
    // survive edits; known fields are overwritten from the live model.
    pub(crate) retained: RetainedDocument,
    // A drop onto a space keeps the tab's position in the combined strip.
    tab_order: Vec<TabId>,
    next_id: u32,
    next_space_id: u64,
    next_pane_id: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub meta: SpaceMeta,
    pub tabs: Vec<Tab>,
    pub active_tab_id: Option<TabId>,
    pub tab_mru: Vec<TabId>,
    pub(crate) persisted_active_tab_id: Option<TabId>,
    pub(crate) tab_groups: Vec<groups::TabGroup>,
    /// The tab a browser page used last, whose main tab its new tabs join. Not saved.
    pub(crate) page_tab: Option<TabId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceView {
    /// Warm editors remain mounted across space switches so their buffers and undo history survive.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_editors: Vec<OpenEditorView>,
    pub spaces: Vec<SpaceMeta>,
    pub active_id: Option<SpaceId>,
    pub space_mru: Vec<SpaceId>,
    /// Phase 1 stamp: set by the workspace service on publish (not by
    /// `Workspace::view`, which has no boot epoch). Defaulted for
    /// retained-document round-trips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
    /// Phase 1 pane projections: set by the workspace service on publish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<PaneProjection>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenEditorView {
    pub space_id: SpaceId,
    pub tab: Tab,
}

#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SpaceView<'a> {
    pub tabs: &'a [Tab],
    pub active_tab_id: Option<TabId>,
    pub tab_mru: Vec<TabId>,
    /// A tab in no group is a main tab of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tab_groups: Vec<groups::TabGroup>,
}

impl Space {
    pub fn tab_at_index(&self, index: usize) -> Option<&Tab> {
        self.tabs.get(index)
    }

    pub fn tab_switcher_order(&self) -> Vec<TabId> {
        let mut ids = self.tab_mru.clone();
        for tab in &self.tabs {
            if !ids.contains(&tab.id) {
                ids.push(tab.id);
            }
        }
        ids
    }

    pub(crate) fn remember_tab(&mut self, id: TabId) {
        self.active_tab_id = Some(id);
        self.page_tab = None;
        touch(&mut self.tab_mru, id);
    }

    pub(crate) fn select_tab(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.cold = false;
            self.remember_tab(id);
        }
    }
}

fn touch<T: PartialEq>(ids: &mut Vec<T>, id: T) {
    if ids.first() != Some(&id) {
        ids.retain(|entry| *entry != id);
        ids.insert(0, id);
    }
}

impl Workspace {
    pub fn new() -> Self {
        Self::default()
    }

    /// True when the loaded document was not already canonical Solid form
    /// (both version markers present and equal to 1), so the service must
    /// back up the original bytes before the first converted write.
    pub fn needs_migration(&self) -> bool {
        self.retained.needs_migration
    }

    pub fn root_migration_done(&self) -> bool {
        self.retained
            .root_unknown
            .get("rootMigrationV1")
            == Some(&serde_json::Value::Bool(true))
    }

    pub fn mark_root_migration_done(&mut self) {
        self.retained
            .root_unknown
            .insert("rootMigrationV1".into(), serde_json::Value::Bool(true));
    }

    /// A space whose saved env is not representable in the local model
    /// (e.g. ssh) is preserved raw. It must never be treated as local for
    /// execution or path authorization.
    pub fn is_remote_preserved(&self, space_id: &str) -> bool {
        self.retained.is_remote_preserved(space_id)
            || self
                .spaces
                .iter()
                .any(|s| s.meta.id == space_id && s.meta.env.is_ssh())
    }

    pub fn is_remote_preserved_space(&self, space_id: &str, env: &WorkspaceEnv) -> bool {
        self.is_remote_preserved(space_id) || env.is_ssh()
    }

    pub fn spaces(&self) -> &[Space] {
        &self.spaces
    }

    pub fn spaces_mut(&mut self) -> &mut [Space] {
        &mut self.spaces
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    pub fn space_for_tab(&self, id: TabId) -> Option<&Space> {
        self.tab_location(id)
            .ok()
            .map(|(space, _)| &self.spaces[space])
    }

    pub fn view(&self) -> WorkspaceView {
        WorkspaceView {
            open_editors: self
                .spaces
                .iter()
                .flat_map(|space| {
                    space
                        .tabs
                        .iter()
                        .filter(|tab| !tab.cold && matches!(tab.kind, TabKind::Editor { .. }))
                        .map(|tab| OpenEditorView {
                            space_id: space.meta.id.clone(),
                            tab: tab.clone(),
                        })
                })
                .collect(),
            spaces: self.spaces.iter().map(|space| space.meta.clone()).collect(),
            active_id: self.active_id.clone(),
            space_mru: self.space_mru.clone(),
            stamp: None,
            panes: Vec::new(),
        }
    }

    pub fn space_view(&self, id: &str) -> Option<SpaceView<'_>> {
        let space = self.spaces.iter().find(|space| space.meta.id == id)?;
        Some(SpaceView {
            tabs: &space.tabs,
            active_tab_id: space.active_tab_id,
            tab_mru: space.tab_switcher_order(),
            tab_groups: space.tab_groups.clone(),
        })
    }

    pub(crate) fn space_index(&self, id: &str) -> Result<usize, WorkspaceError> {
        self.spaces
            .iter()
            .position(|space| space.meta.id == id)
            .ok_or(WorkspaceError::UnknownSpace)
    }

    pub(crate) fn tab_location(&self, id: TabId) -> Result<(usize, usize), WorkspaceError> {
        self.spaces
            .iter()
            .enumerate()
            .find_map(|(space_index, space)| {
                space
                    .tabs
                    .iter()
                    .position(|tab| tab.id == id)
                    .map(|tab_index| (space_index, tab_index))
            })
            .ok_or(WorkspaceError::UnknownTab)
    }
}

#[cfg(test)]
#[path = "tests/model.rs"]
mod model_tests;
