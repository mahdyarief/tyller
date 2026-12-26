use super::*;

#[test]
fn app_sees_the_tabs_it_may_open() {
    let editor = TabKind::Editor {
        path: "/w/a.rs".into(),
        dirty: false,
        preview: false,
        override_language: None,
    };
    assert!(remote_visible(&editor));
    // Private terminals too, as in React (owner, 2026-12-17).
    let private = TabKind::Terminal(tyller_state::workspace::TerminalTab {
        active_leaf_id: 1,
        tree: tyller_state::workspace::PaneNode::leaf(1, None),
        cwd: None,
        blocks: false,
        private: true,
        custom_title: None,
        shell: None,
    });
    assert!(remote_visible(&private));
    assert!(remote_visible(&TabKind::Preview {
        url: "http://localhost:3000".into()
    }));
    assert!(remote_visible(&TabKind::GitHistory {
        repo_root: "/w".into()
    }));
    assert!(remote_visible(&TabKind::Review {
        repo_root: "/w".into()
    }));
    assert!(remote_visible(&TabKind::GitDiff {
        path: "/w/a.rs".into(),
        repo_root: "/w".into(),
        mode: tyller_state::workspace::GitDiffMode::Worktree,
        original_path: None,
        preview: false,
    }));
}
