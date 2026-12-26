//! The commands a page sends to the workspace.

use serde::{Deserialize, Serialize};
use specta::Type;
use tyller_workspace_core::env::WorkspaceEnv;

use super::paths::is_markdown;
use super::{pane, GitDiffMode, SpaceId, TabId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OpenTab {
    Terminal {
        cwd: Option<String>,
        blocks: bool,
        private: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
    },
    AgentGroup {
        cwd: Option<String>,
        title: String,
        instances: u8,
    },
    Editor {
        path: String,
        pin: bool,
    },
    Markdown {
        path: String,
    },
    Preview {
        url: String,
    },
    GitDiff {
        path: String,
        repo_root: String,
        mode: GitDiffMode,
        original_path: Option<String>,
        title: Option<String>,
        pin: bool,
    },
    GitHistory {
        repo_root: String,
        branch: Option<String>,
    },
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
#[serde(rename_all = "camelCase")]
pub enum TabEdge {
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Previous,
    Next,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WorkspaceCommand {
    CreateSpace {
        name: String,
        root: Option<String>,
        env: WorkspaceEnv,
    },
    RenameSpace {
        space_id: SpaceId,
        name: String,
    },
    SetOrchestration {
        space_id: SpaceId,
        enabled: bool,
        expected_revision: u32,
        activation_epoch: u32,
    },
    SetSpaceRoot {
        space_id: SpaceId,
        root: Option<String>,
    },
    SetSpaceColor {
        space_id: SpaceId,
        color: Option<u8>,
    },
    SetSpaceView {
        space_id: SpaceId,
        view: Option<String>,
    },
    ReorderSpaces {
        ordered_ids: Vec<SpaceId>,
    },
    SwitchSpace {
        space_id: SpaceId,
    },
    CycleSpace {
        step: Step,
    },
    OpenTab {
        space_id: SpaceId,
        tab: OpenTab,
        activate: bool,
    },
    /// Opens a terminal as a new main tab, at the end of the strip.
    OpenWorkspace {
        space_id: SpaceId,
        cwd: Option<String>,
    },
    FocusTab {
        tab_id: TabId,
    },
    /// `index` counts main tabs.
    FocusTabByIndex {
        space_id: SpaceId,
        index: u32,
    },
    /// Within the card of the tab; `gap` counts the tabs of the Space.
    ReorderTabByGap {
        tab_id: TabId,
        gap: i32,
    },
    /// Moves the main tab that holds `tab_id`; `gap` counts main tabs.
    ReorderWorkspaceByGap {
        tab_id: TabId,
        gap: i32,
    },
    MoveTab {
        tab_id: TabId,
        target_space_id: SpaceId,
    },
    PlaceTab {
        tab_id: TabId,
        target_tab_id: TabId,
        edge: TabEdge,
    },
    /// A new card with `tab_id`, beside the card of `target_tab_id`.
    SplitCard {
        tab_id: TabId,
        target_tab_id: TabId,
        edge: pane::PaneDirection,
    },
    /// Moves every tab of the card of `tab_id` to the card beside it, after its tabs.
    JoinCard {
        tab_id: TabId,
        /// Brings `tab_id` in front; a page does that for itself only.
        activate: bool,
    },
    ResizeCards {
        space_id: SpaceId,
        split_id: u32,
        ratios: Vec<f64>,
    },
    RenameTab {
        tab_id: TabId,
        title: String,
    },
    PinTab {
        tab_id: TabId,
    },
    SetEditorDirty {
        tab_id: TabId,
        dirty: bool,
    },
    SetOverrideLanguage {
        tab_id: TabId,
        language: Option<String>,
    },
    SetMarkdownView {
        tab_id: TabId,
        rendered: bool,
    },
    SetPreviewUrl {
        tab_id: TabId,
        url: String,
    },
    RetargetPath {
        #[serde(default)]
        env: WorkspaceEnv,
        from: String,
        to: String,
    },
}

impl OpenTab {
    pub fn launch_file(path: String) -> Self {
        if is_markdown(&path) {
            Self::Markdown { path }
        } else {
            Self::Editor { path, pin: true }
        }
    }
}
