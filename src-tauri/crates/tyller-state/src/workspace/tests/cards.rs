use super::*;
use crate::workspace::persistence::{load_workspace, save_workspace};
use serde_json::{json, Value};

fn workspace(tabs: usize) -> (Workspace, Vec<TabId>) {
    let tabs: Vec<_> = (0..tabs)
        .map(|i| json!({"kind": "terminal", "tree": {"kind": "leaf", "cwd": format!("/t{i}"), "active": true}}))
        .collect();
    let bytes = serde_json::to_vec(&json!({
        "version": 1, "schemaVersion": 1, "activeId": "a",
        "spaces": [{"id": "a", "name": "A", "root": null, "env": {"kind": "local"}, "createdAt": 0, "updatedAt": 0}],
        "state:a": {"tabs": tabs, "activeTabIndex": 0}
    }))
    .unwrap();
    let mut ws = load_workspace(&bytes).unwrap();
    ws.select_space("a").unwrap();
    let ids = ws.spaces[0].tab_ids();
    // All in one main tab, as a Space with cards had them.
    ws.spaces[0].tab_groups = vec![TabGroup::of(ids.clone(), ids[0])];
    ws.sync_groups();
    (ws, ids)
}

fn split(
    ws: &mut Workspace,
    tab: TabId,
    target: TabId,
    edge: PaneDirection,
) -> Result<Option<TabId>, WorkspaceError> {
    ws.apply(
        WorkspaceCommand::SplitCard {
            tab_id: tab,
            target_tab_id: target,
            edge,
        },
        0.0,
    )
}

fn tree(ws: &Workspace) -> Option<&WorkspaceLayout> {
    ws.spaces[0]
        .tab_groups
        .iter()
        .find_map(|group| group.layout.as_ref())
}

/// Tabs of each card, the one in front first.
fn shape(ws: &Workspace) -> Vec<(TabId, Vec<TabId>)> {
    tree(ws).map_or_else(Vec::new, |layout| {
        layout
            .cards()
            .iter()
            .map(|c| (c.active_tab_id, c.tabs.clone()))
            .collect()
    })
}

#[test]
fn a_tab_moves_to_a_card_of_its_own_and_back() {
    let (mut ws, t) = workspace(3);
    assert!(tree(&ws).is_none());
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    assert_eq!(shape(&ws), [(t[0], vec![t[0], t[2]]), (t[1], vec![t[1]])]);
    assert_eq!(
        ws.spaces[0].active_tab_id,
        Some(t[0]),
        "a split keeps the focus"
    );
    assert!(ws.spaces[0].tabs[..2].iter().all(|tab| !tab.cold));

    ws.apply(
        WorkspaceCommand::PlaceTab {
            tab_id: t[2],
            target_tab_id: t[1],
            edge: TabEdge::Before,
        },
        0.0,
    )
    .unwrap();
    assert_eq!(shape(&ws), [(t[0], vec![t[0]]), (t[1], vec![t[2], t[1]])]);
    // Closing the others stays within the card.
    let policy = crate::workspace::close::ClosePolicy {
        confirm_running_terminal: false,
    };
    let others = crate::workspace::close::CloseTarget::OtherTabs { anchor_id: t[1] };
    assert_eq!(
        ws.close_plan(others, policy, |_| false)
            .unwrap()
            .close_tab_ids,
        [t[2]]
    );

    ws.apply(
        WorkspaceCommand::PlaceTab {
            tab_id: t[0],
            target_tab_id: t[2],
            edge: TabEdge::Before,
        },
        0.0,
    )
    .unwrap();
    assert!(tree(&ws).is_none(), "one card is no layout");
}

#[test]
fn splits_nest_by_direction_and_stop_at_four_cards() {
    let (mut ws, t) = workspace(6);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    split(&mut ws, t[2], t[1], PaneDirection::Down).unwrap();
    split(&mut ws, t[3], t[0], PaneDirection::Left).unwrap();
    let Some(WorkspaceLayout::Split {
        dir: SplitDir::Row,
        children,
        ratios,
        ..
    }) = tree(&ws)
    else {
        panic!()
    };
    assert_eq!(ratios, &[0.25, 0.25, 0.5]);
    assert!(matches!(
        &children[2],
        WorkspaceLayout::Split {
            dir: SplitDir::Col,
            ..
        }
    ));
    let before = ws.clone();
    assert_eq!(
        split(&mut ws, t[4], t[0], PaneDirection::Up),
        Err(WorkspaceError::InvalidValue)
    );
    assert_eq!(ws, before);
    // A tab alone in its card may still move at the limit.
    split(&mut ws, t[3], t[1], PaneDirection::Right).unwrap();
    assert_eq!(shape(&ws).len(), 4);
}

#[test]
fn a_tab_cannot_split_off_from_itself() {
    let (mut ws, t) = workspace(1);
    assert_eq!(
        split(&mut ws, t[0], t[0], PaneDirection::Right),
        Err(WorkspaceError::InvalidValue)
    );
    assert!(tree(&ws).is_none());
}

#[test]
fn a_new_tab_joins_the_card_in_use_and_a_closed_card_gives_its_room() {
    let (mut ws, t) = workspace(2);
    split(&mut ws, t[1], t[0], PaneDirection::Down).unwrap();
    ws.apply(WorkspaceCommand::FocusTab { tab_id: t[1] }, 0.0)
        .unwrap();
    let open = |ws: &mut Workspace, activate| {
        let tab = OpenTab::Terminal {
            cwd: None,
            blocks: false,
            private: false,
            shell: None,
        };
        ws.apply(
            WorkspaceCommand::OpenTab {
                space_id: "a".into(),
                tab,
                activate,
            },
            0.0,
        )
        .unwrap()
        .unwrap()
    };
    let new = open(&mut ws, true);
    let quiet = open(&mut ws, false);
    assert_eq!(
        shape(&ws),
        [(t[0], vec![t[0]]), (new, vec![t[1], new, quiet])]
    );

    let target = crate::workspace::close::CloseTarget::Tab { tab_id: t[0] };
    let policy = crate::workspace::close::ClosePolicy {
        confirm_running_terminal: false,
    };
    let plan = ws.close_plan(target, policy, |_| false).unwrap();
    ws.apply_close(plan, policy, |_| false).unwrap();
    assert!(tree(&ws).is_none());
}

#[test]
fn a_new_tab_of_a_page_joins_the_card_the_page_uses() {
    let (mut ws, t) = workspace(2);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    ws.spaces[0].use_card_of(t[1]);
    let tab = OpenTab::Terminal {
        cwd: None,
        blocks: false,
        private: false,
        shell: None,
    };
    let new = ws.apply_for_browser(
        WorkspaceCommand::OpenTab {
            space_id: "a".into(),
            tab,
            activate: false,
        },
        0.0,
    );
    assert_eq!(shape(&ws)[1], (t[1], vec![t[1], new.unwrap().unwrap()]));
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[0]));
}

#[test]
fn ratios_are_checked() {
    let (mut ws, t) = workspace(2);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    let resize = |ws: &mut Workspace, ratios: Vec<f64>| {
        ws.apply(
            WorkspaceCommand::ResizeCards {
                space_id: "a".into(),
                split_id: 1,
                ratios,
            },
            0.0,
        )
    };
    resize(&mut ws, vec![3.0, 1.0]).unwrap();
    assert!(
        matches!(tree(&ws), Some(WorkspaceLayout::Split { ratios, .. }) if ratios == &[0.75, 0.25])
    );
    for bad in [vec![1.0], vec![1.0, 0.0], vec![f64::NAN, 1.0]] {
        assert_eq!(resize(&mut ws, bad), Err(WorkspaceError::InvalidValue));
    }
}

#[test]
fn cards_survive_a_restart_and_old_or_damaged_data_keeps_every_tab() {
    let (mut ws, t) = workspace(3);
    let plain: Value = serde_json::from_slice(&save_workspace(&ws).unwrap()).unwrap();
    assert!(
        plain["state:a"]["tabGroups"]["groups"][0]
            .get("layout")
            .is_none(),
        "one card is no layout"
    );
    split(&mut ws, t[2], t[0], PaneDirection::Right).unwrap();
    let bytes = save_workspace(&ws).unwrap();
    let again = load_workspace(&bytes).unwrap();
    assert!(again.retained.is_canonical());
    let ids = again.spaces[0].tab_ids();
    assert_eq!(
        shape(&again),
        [(ids[0], vec![ids[0], ids[1]]), (ids[2], vec![ids[2]])]
    );
    assert!(
        again.spaces[0].tabs.iter().all(|tab| tab.cold),
        "loading starts no shell"
    );
    assert_eq!(save_workspace(&again).unwrap(), bytes);

    let store: Value = serde_json::from_slice(&bytes).unwrap();
    for bad in [
        json!(7),
        json!({"kind": "split", "id": 1, "dir": "row", "ratios": [0.5], "children": []}),
        json!({"kind": "split", "id": 1, "dir": "row", "ratios": [0.5, 0.5], "children": [
            {"kind": "card", "tabs": [0], "activeTabId": 0}, {"kind": "card", "tabs": [0], "activeTabId": 0}]}),
    ] {
        let mut store = store.clone();
        store["state:a"]["tabGroups"]["groups"][0]["layout"] = bad;
        let ws = load_workspace(&serde_json::to_vec(&store).unwrap()).unwrap();
        assert!(tree(&ws).is_none());
        assert_eq!(ws.spaces[0].tabs.len(), 3);
    }
}

#[test]
fn a_page_sees_only_its_tabs_and_its_own_choice_in_front() {
    let (mut ws, t) = workspace(4);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    let space = &ws.spaces[0];
    let layout = |tabs: &[TabId], active| {
        space
            .groups(tabs, active)
            .into_iter()
            .find_map(|group| group.layout)
    };
    let Some(WorkspaceLayout::Split { children, .. }) = layout(&[t[0], t[1], t[3]], Some(t[1]))
    else {
        panic!()
    };
    assert_eq!(
        children[1],
        WorkspaceLayout::Card(Card {
            tabs: vec![t[1]],
            active_tab_id: t[1]
        })
    );
    assert!(layout(&[t[0], t[3]], None).is_none());
}

#[test]
fn a_file_open_in_another_card_is_shown_there_under_either_spelling() {
    let (mut ws, ids) = workspace(2);
    let open = |ws: &mut Workspace, path: &str| {
        let tab = OpenTab::Editor {
            path: path.into(),
            pin: true,
        };
        ws.apply(
            WorkspaceCommand::OpenTab {
                space_id: "a".into(),
                tab,
                activate: true,
            },
            0.0,
        )
        .unwrap()
        .unwrap()
    };
    let file = open(&mut ws, r"D:\project\Other.ts");
    split(&mut ws, file, ids[0], PaneDirection::Right).unwrap();
    ws.apply(WorkspaceCommand::FocusTab { tab_id: ids[1] }, 0.0)
        .unwrap();
    let before = shape(&ws);
    assert_eq!(open(&mut ws, "d:/project/Other.ts"), file);
    assert_eq!(ws.spaces[0].active_tab_id, Some(file));
    assert_eq!(shape(&ws), before);
    // Another file joins the card in use, which is now the one of the first.
    let other = open(&mut ws, "d:/project/other.ts");
    assert_eq!(shape(&ws).last().unwrap(), &(other, vec![file, other]));
}

fn join(ws: &mut Workspace, tab: TabId) -> Result<Option<TabId>, WorkspaceError> {
    ws.apply(
        WorkspaceCommand::JoinCard {
            tab_id: tab,
            activate: true,
        },
        0.0,
    )
}

#[test]
fn joining_undoes_a_split_to_the_right_or_down() {
    for edge in [PaneDirection::Right, PaneDirection::Down] {
        let (mut ws, t) = workspace(3);
        split(&mut ws, t[1], t[0], edge).unwrap();
        join(&mut ws, t[1]).unwrap();
        assert!(tree(&ws).is_none(), "one card is no layout");
        // After the tabs of the other card, with the tab in front still in front.
        assert_eq!(ws.spaces[0].tab_ids(), [t[0], t[2], t[1]]);
        assert_eq!(ws.spaces[0].active_tab_id, Some(t[1]));
        assert_eq!(ws.spaces[0].tab_groups[0].tabs, [t[0], t[2], t[1]]);
        assert_eq!(ws.tab_order, ws.spaces[0].tab_ids());
        assert_eq!(join(&mut ws, t[1]), Err(WorkspaceError::InvalidValue));
    }
}

#[test]
fn the_first_card_joins_the_next_one() {
    let (mut ws, t) = workspace(4);
    split(&mut ws, t[2], t[0], PaneDirection::Right).unwrap();
    ws.apply(
        WorkspaceCommand::PlaceTab {
            tab_id: t[3],
            target_tab_id: t[2],
            edge: TabEdge::After,
        },
        0.0,
    )
    .unwrap();
    join(&mut ws, t[1]).unwrap();
    assert!(tree(&ws).is_none());
    assert_eq!(ws.spaces[0].tab_ids(), [t[2], t[3], t[0], t[1]]);
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[1]));
}

#[test]
fn a_joined_card_gives_its_room_to_the_card_it_was_split_from() {
    let (mut ws, t) = workspace(4);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    split(&mut ws, t[2], t[0], PaneDirection::Right).unwrap();
    let three = shape(&ws);
    assert_eq!(three.len(), 3);
    split(&mut ws, t[3], t[1], PaneDirection::Down).unwrap();
    // Four cards: back to the card above, not to the previous column.
    join(&mut ws, t[3]).unwrap();
    assert_eq!(
        shape(&ws),
        [
            (t[0], vec![t[0]]),
            (t[2], vec![t[2]]),
            (t[3], vec![t[1], t[3]])
        ]
    );
    // Three: the room goes back too, so the others keep their size.
    join(&mut ws, t[2]).unwrap();
    assert_eq!(
        shape(&ws),
        [(t[2], vec![t[0], t[2]]), (t[3], vec![t[1], t[3]])]
    );
    assert!(
        matches!(tree(&ws), Some(WorkspaceLayout::Split { ratios, .. }) if ratios == &[0.5, 0.5])
    );
}

#[test]
fn a_card_beside_a_place_split_again_joins_its_first_card() {
    let (mut ws, t) = workspace(3);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    split(&mut ws, t[2], t[0], PaneDirection::Down).unwrap();
    join(&mut ws, t[1]).unwrap();
    assert_eq!(shape(&ws), [(t[1], vec![t[0], t[1]]), (t[2], vec![t[2]])]);
}

#[test]
fn a_joined_card_moves_all_its_tabs_of_any_kind_and_survives_a_restart() {
    let (mut ws, t) = workspace(2);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    ws.apply(WorkspaceCommand::FocusTab { tab_id: t[1] }, 0.0)
        .unwrap();
    let mut open = |tab| {
        ws.apply(
            WorkspaceCommand::OpenTab {
                space_id: "a".into(),
                tab,
                activate: false,
            },
            0.0,
        )
        .unwrap()
        .unwrap()
    };
    let blocks = open(OpenTab::Terminal {
        cwd: None,
        blocks: true,
        private: false,
        shell: None,
    });
    let review = open(OpenTab::Review {
        repo_root: "/repo".into(),
    });
    assert_eq!(shape(&ws)[1], (t[1], vec![t[1], blocks, review]));
    let before: Vec<_> = ws.spaces[0].tabs.clone();
    join(&mut ws, t[1]).unwrap();
    assert!(tree(&ws).is_none());
    assert_eq!(
        ws.spaces[0].tabs, before,
        "no tab is changed, closed or put to sleep"
    );
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[1]));
    let again = load_workspace(&save_workspace(&ws).unwrap()).unwrap();
    assert!(tree(&again).is_none());
    // A Review tab is never saved.
    assert_eq!(again.spaces[0].tab_groups[0].tabs.len(), 3);
}

#[test]
fn a_page_joins_cards_without_changing_the_tab_in_front_of_the_desktop() {
    let (mut ws, t) = workspace(3);
    split(&mut ws, t[1], t[0], PaneDirection::Right).unwrap();
    split(&mut ws, t[2], t[1], PaneDirection::Down).unwrap();
    ws.apply(
        WorkspaceCommand::JoinCard {
            tab_id: t[2],
            activate: false,
        },
        0.0,
    )
    .unwrap();
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[0]));
    assert_eq!(shape(&ws), [(t[0], vec![t[0]]), (t[2], vec![t[1], t[2]])]);
}
