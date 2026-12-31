use super::*;
use crate::workspace::close::{ClosePolicy, CloseTarget};
use crate::workspace::pane::PaneDirection;
use crate::workspace::persistence::{load_workspace, save_workspace};
use serde_json::json;
use WorkspaceCommand::{
    FocusTab, FocusTabByIndex, MoveTab, OpenWorkspace, PlaceTab, ReorderTabByGap,
    ReorderWorkspaceByGap, ResizeCards, SplitCard,
};

const POLICY: ClosePolicy = ClosePolicy {
    confirm_running_terminal: true,
};

fn saved(tabs: usize, more: Value) -> Vec<u8> {
    let tabs: Vec<_> = (0..tabs)
        .map(|i| json!({"kind": "terminal", "tree": {"kind": "leaf", "cwd": format!("/t{i}"), "active": true}}))
        .collect();
    let mut state = json!({"tabs": tabs, "activeTabIndex": 0});
    state
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    let space = |id: &str| json!({"id": id, "name": id, "root": null, "env": {"kind": "local"}, "createdAt": 0, "updatedAt": 0});
    serde_json::to_vec(&json!({
        "version": 1, "schemaVersion": 1, "activeId": "a", "spaces": [space("a"), space("b")],
        "state:a": state,
        "state:b": {"tabs": [{"kind": "terminal", "tree": {"kind": "leaf", "cwd": "/b", "active": true}}], "activeTabIndex": 0}
    }))
    .unwrap()
}

fn workspace(tabs: usize) -> (Workspace, Vec<TabId>) {
    let mut ws = load_workspace(&saved(tabs, json!({}))).unwrap();
    ws.select_space("a").unwrap();
    let ids = ws.spaces[0].tab_ids();
    (ws, ids)
}

fn run(ws: &mut Workspace, command: WorkspaceCommand) -> Option<TabId> {
    ws.apply(command, 0.0).unwrap()
}

fn shell(private: bool) -> OpenTab {
    OpenTab::Terminal {
        cwd: None,
        blocks: false,
        private,
        shell: None,
    }
}

fn open(ws: &mut Workspace, activate: bool) -> TabId {
    run(
        ws,
        WorkspaceCommand::OpenTab {
            space_id: "a".into(),
            tab: shell(false),
            activate,
        },
    )
    .unwrap()
}

fn close(ws: &mut Workspace, target: CloseTarget) {
    let plan = ws.close_plan(target, POLICY, |_| false).unwrap();
    ws.apply_close(plan, POLICY, |_| false).unwrap();
}

/// The strip: the tabs of every main tab.
fn strip(ws: &Workspace) -> Vec<Vec<TabId>> {
    let space = &ws.spaces[0];
    space
        .main_tabs()
        .into_iter()
        .map(|id| space.main_tab_members(id))
        .collect()
}

fn titles(ws: &Workspace) -> Vec<String> {
    ws.spaces[0]
        .tabs
        .iter()
        .map(|tab| tab.label().to_owned())
        .collect()
}

fn cards(children: Value) -> Value {
    json!({"kind": "split", "id": 1, "dir": "row", "ratios": [0.5, 0.5], "children": children})
}

fn two_cards() -> Value {
    cards(
        json!([{"kind": "card", "tabs": [0, 2], "activeTabId": 2}, {"kind": "card", "tabs": [1], "activeTabId": 1}]),
    )
}

#[test]
fn a_file_without_groups_shows_every_tab_as_a_main_tab() {
    let bytes = saved(3, json!({}));
    let ws = load_workspace(&bytes).unwrap();
    let ids = ws.spaces[0].tab_ids();
    assert_eq!(
        strip(&ws),
        ids.iter().map(|id| vec![*id]).collect::<Vec<_>>()
    );
    assert_eq!(titles(&ws), ["t0", "t1", "t2"]);
    assert_eq!(ws.spaces[0].active_tab_id, Some(ids[0]));
    let again: Value = serde_json::from_slice(&save_workspace(&ws).unwrap()).unwrap();
    assert!(again["state:a"].get("tabGroups").is_none());
}

#[test]
fn a_file_with_cards_becomes_one_main_tab_with_that_layout() {
    let ws = load_workspace(&saved(4, json!({"cards": two_cards()}))).unwrap();
    let ids = ws.spaces[0].tab_ids();
    assert_eq!(strip(&ws), std::slice::from_ref(&ids));
    assert_eq!(titles(&ws), ["t0", "t1", "t2", "t3"]);
    assert!(matches!(
        ws.spaces[0].tab_groups[0].layout,
        Some(WorkspaceLayout::Split { .. })
    ));
    assert!(
        ws.spaces[0].tabs.iter().all(|tab| tab.cold),
        "loading starts no shell"
    );
    let bytes = save_workspace(&ws).unwrap();
    let store: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(store["state:a"].get("cards").is_none());
    assert_eq!(store["state:a"]["tabs"].as_array().unwrap().len(), 4);
    let again = load_workspace(&bytes).unwrap();
    assert_eq!(again.spaces[0].tab_groups, ws.spaces[0].tab_groups);
    assert_eq!(save_workspace(&again).unwrap(), bytes);
}

#[test]
fn groups_and_their_agent_return_from_disk() {
    let (mut ws, t) = workspace(3);
    let sub = open(&mut ws, true);
    let worker = open(&mut ws, false);
    ws.place_agent_tab(worker, Some("opencode")).unwrap();
    assert_eq!(
        strip(&ws),
        [vec![t[0], sub], vec![t[1]], vec![t[2]], vec![worker]]
    );
    let again = load_workspace(&save_workspace(&ws).unwrap()).unwrap();
    let ids = again.spaces[0].tab_ids();
    assert_eq!(
        strip(&again),
        [
            vec![ids[0], ids[1]],
            vec![ids[2]],
            vec![ids[3]],
            vec![ids[4]]
        ]
    );
    assert_eq!(
        again.spaces[0].tab_groups[1].agent.as_deref(),
        Some("opencode")
    );
}

#[test]
fn damaged_groups_never_cost_a_tab() {
    let group = |tabs: Value| json!({"tabs": tabs, "activeTabId": 0});
    for (groups, expected) in [
        (
            json!([group(json!([0, 1])), group(json!([1, 2]))]),
            vec![2, 1, 1],
        ),
        (
            json!([group(json!([0, 9])), group(json!([1, 2]))]),
            vec![1, 2, 1],
        ),
        (
            json!([
                group(json!([0, 0])),
                7,
                group(json!("x")),
                group(json!([0, 3]))
            ]),
            vec![2, 1, 1],
        ),
        (
            json!([{"tabs": [0, 1], "activeTabId": 9, "layout": {"kind": "split"}}]),
            vec![2, 1, 1],
        ),
        (json!("x"), vec![1, 1, 1, 1]),
    ] {
        let more = json!({"tabGroups": {"tabCount": 4, "groups": groups}});
        let ws = load_workspace(&saved(4, more)).unwrap();
        assert_eq!(
            strip(&ws).iter().map(Vec::len).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(ws.spaces[0].tabs.len(), 4);
    }
    // The same split id in two groups: the second tree is dropped, not its tabs.
    let tree = |a: u32, b: u32| {
        cards(
            json!([{"kind": "card", "tabs": [a], "activeTabId": a}, {"kind": "card", "tabs": [b], "activeTabId": b}]),
        )
    };
    let more = json!({"tabGroups": {"tabCount": 4, "groups": [
        {"tabs": [0, 1], "activeTabId": 0, "layout": tree(0, 1)}, {"tabs": [2, 3], "activeTabId": 2, "layout": tree(2, 3)}]}});
    let ws = load_workspace(&saved(4, more)).unwrap();
    let layouts: Vec<_> = ws.spaces[0]
        .tab_groups
        .iter()
        .map(|g| g.layout.is_some())
        .collect();
    assert_eq!(layouts, [true, false]);
}

#[test]
fn groups_of_another_number_of_tabs_are_ignored() {
    // The older build keeps `tabGroups` as it is while it opens and closes tabs.
    let stale = json!({"tabCount": 3, "groups": [{"tabs": [0, 1, 2], "activeTabId": 0}]});
    let ws = load_workspace(&saved(4, json!({"tabGroups": stale}))).unwrap();
    assert_eq!(strip(&ws).len(), 4);
    let ws = load_workspace(&saved(4, json!({"tabGroups": stale, "cards": two_cards()}))).unwrap();
    assert_eq!(strip(&ws).len(), 1, "its own cards are read then");
}

#[test]
fn a_new_tab_joins_the_main_tab_in_use_and_a_new_workspace_stands_last() {
    let (mut ws, t) = workspace(2);
    let sub = open(&mut ws, true);
    let own = run(
        &mut ws,
        OpenWorkspace {
            space_id: "a".into(),
            cwd: Some("/new".into()),
        },
    )
    .unwrap();
    assert_eq!(strip(&ws), [vec![t[0], sub], vec![t[1]], vec![own]]);
    assert_eq!(ws.spaces[0].active_tab_id, Some(own));
    let private = run(
        &mut ws,
        WorkspaceCommand::OpenTab {
            space_id: "a".into(),
            tab: shell(true),
            activate: true,
        },
    )
    .unwrap();
    let after = open(&mut ws, true);
    assert_eq!(
        strip(&ws)[2..],
        [vec![own], vec![private], vec![after]],
        "private stays alone"
    );
    // The index counts main tabs, and shows what each had in front.
    run(
        &mut ws,
        FocusTabByIndex {
            space_id: "a".into(),
            index: 0,
        },
    );
    assert_eq!(ws.spaces[0].active_tab_id, Some(sub));
    assert_eq!(
        ws.apply(
            FocusTabByIndex {
                space_id: "a".into(),
                index: 5
            },
            0.0
        ),
        Err(WorkspaceError::UnknownTab)
    );
}

#[test]
fn a_page_opens_beside_its_own_tab_and_a_window_beside_the_one_it_shows() {
    let (mut ws, t) = workspace(2);
    ws.spaces[0].use_card_of(t[1]);
    let command = || WorkspaceCommand::OpenTab {
        space_id: "a".into(),
        tab: shell(false),
        activate: false,
    };
    let of_page = ws.apply_for_browser(command(), 0.0).unwrap().unwrap();
    let of_window = ws.apply_in_window("main", command(), 0.0).unwrap().unwrap();
    assert_eq!(strip(&ws), [vec![t[0], of_window], vec![t[1], of_page]]);
    // The tab the page used last is gone: the one in front counts.
    ws.spaces[0].use_card_of(t[1]);
    close(&mut ws, CloseTarget::Tab { tab_id: t[1] });
    let next = ws.apply_for_browser(command(), 0.0).unwrap().unwrap();
    assert_eq!(strip(&ws), [vec![t[0], of_window, next], vec![of_page]]);
}

#[test]
fn two_devices_that_open_the_coordinator_share_one_tab() {
    let (mut ws, t) = workspace(3);
    ws.spaces[0].use_card_of(t[1]);
    let open = |url: &str, activate| WorkspaceCommand::OpenTab {
        space_id: "a".into(),
        tab: OpenTab::Preview { url: url.into() },
        activate,
    };
    let coordinator = "tyller://Coordinator";
    let phone = ws.apply_for_browser(open(coordinator, true), 0.0).unwrap();
    let before = strip(&ws);
    run(&mut ws, FocusTab { tab_id: t[0] });
    let desktop = ws
        .apply_in_window("main", open(coordinator, true), 0.0)
        .unwrap();
    assert_eq!((desktop, ws.spaces[0].active_tab_id), (phone, phone));
    // No tab moved to another card, and none is new.
    assert_eq!(strip(&ws), before);
    run(&mut ws, FocusTab { tab_id: t[0] });
    assert_eq!(run(&mut ws, open(coordinator, false)), phone);
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[0]));
    // Other pages may still be open twice.
    let page = "https://example.com";
    let first = run(&mut ws, open(page, false)).unwrap();
    assert_ne!(run(&mut ws, open(page, false)).unwrap(), first);
}

#[test]
fn a_preview_gives_its_place_only_within_its_row() {
    let (mut ws, t) = workspace(2);
    let file = |ws: &mut Workspace, path: &str| {
        let tab = OpenTab::Editor {
            path: path.into(),
            pin: false,
        };
        run(
            ws,
            WorkspaceCommand::OpenTab {
                space_id: "a".into(),
                tab,
                activate: true,
            },
        )
        .unwrap()
    };
    file(&mut ws, "/one");
    let two = file(&mut ws, "/two");
    assert_eq!(strip(&ws), [vec![t[0], two], vec![t[1]]]);
    run(&mut ws, FocusTab { tab_id: t[1] });
    let three = file(&mut ws, "/three");
    assert_eq!(strip(&ws), [vec![t[0], two], vec![t[1], three]]);
}

#[test]
fn both_strips_reorder_on_their_own() {
    let (mut ws, t) = workspace(3);
    let sub = open(&mut ws, true);
    run(
        &mut ws,
        ReorderWorkspaceByGap {
            tab_id: sub,
            gap: 2,
        },
    );
    assert_eq!(strip(&ws), [vec![t[1]], vec![t[0], sub], vec![t[2]]]);
    run(
        &mut ws,
        ReorderTabByGap {
            tab_id: sub,
            gap: 0,
        },
    );
    assert_eq!(
        strip(&ws),
        [vec![t[1]], vec![sub, t[0]], vec![t[2]]],
        "stays in its main tab"
    );
    run(
        &mut ws,
        ReorderWorkspaceByGap {
            tab_id: t[2],
            gap: -4,
        },
    );
    run(
        &mut ws,
        ReorderWorkspaceByGap {
            tab_id: t[1],
            gap: 99,
        },
    );
    assert_eq!(strip(&ws), [vec![t[2]], vec![sub, t[0]], vec![t[1]]]);
    // Beside another main tab it is one of its own; in another Space too.
    run(
        &mut ws,
        PlaceTab {
            tab_id: sub,
            target_tab_id: t[1],
            edge: TabEdge::After,
        },
    );
    assert_eq!(strip(&ws), [vec![t[2]], vec![t[0]], vec![t[1]], vec![sub]]);
}

#[test]
fn split_ids_are_unique_across_groups() {
    let (mut ws, t) = workspace(2);
    let a = open(&mut ws, true);
    run(
        &mut ws,
        SplitCard {
            tab_id: a,
            target_tab_id: t[0],
            edge: PaneDirection::Right,
        },
    );
    run(&mut ws, FocusTab { tab_id: t[1] });
    let b = open(&mut ws, true);
    run(
        &mut ws,
        SplitCard {
            tab_id: b,
            target_tab_id: t[1],
            edge: PaneDirection::Down,
        },
    );
    run(
        &mut ws,
        ResizeCards {
            space_id: "a".into(),
            split_id: 2,
            ratios: vec![3.0, 1.0],
        },
    );
    let ratios: Vec<_> = ws.spaces[0]
        .tab_groups
        .iter()
        .map(|group| match &group.layout {
            Some(WorkspaceLayout::Split { id, ratios, .. }) => (*id, ratios.clone()),
            _ => panic!("no split"),
        })
        .collect();
    assert_eq!(ratios, [(1, vec![0.5, 0.5]), (2, vec![0.75, 0.25])]);
}

#[test]
fn a_tab_in_the_background_wakes_nothing() {
    let ws = json!({"tabGroups": {"tabCount": 3, "groups": [{"tabs": [1, 2], "activeTabId": 1, "layout":
        cards(json!([{"kind": "card", "tabs": [1], "activeTabId": 1}, {"kind": "card", "tabs": [2], "activeTabId": 2}]))}]}});
    let mut ws = load_workspace(&saved(3, ws)).unwrap();
    ws.select_space("a").unwrap();
    let t = ws.spaces[0].tab_ids();
    let awake = |ws: &Workspace| -> Vec<_> {
        ws.spaces[0]
            .tabs
            .iter()
            .filter(|tab| !tab.cold)
            .map(|tab| tab.id)
            .collect()
    };
    let quiet = open(&mut ws, false);
    ws.place_agent_tab(quiet, Some("codex")).unwrap();
    assert_eq!(awake(&ws), [t[0]]);
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[0]));
    run(&mut ws, FocusTab { tab_id: t[2] });
    assert_eq!(awake(&ws), t, "every card of the main tab in front");
}

#[test]
fn agents_have_one_main_tab_each_and_it_goes_with_its_last_tab() {
    let (mut ws, t) = workspace(1);
    let start = |ws: &mut Workspace, agent: Option<&str>| {
        let tab = open(ws, false);
        ws.place_agent_tab(tab, agent).unwrap();
        tab
    };
    let coordinator = start(&mut ws, None);
    let one = start(&mut ws, Some("opencode"));
    let codex = start(&mut ws, Some("codex"));
    let two = start(&mut ws, Some("opencode"));
    assert_eq!(
        strip(&ws),
        [vec![t[0]], vec![coordinator], vec![one, two], vec![codex]]
    );
    close(&mut ws, CloseTarget::Group { tab_id: two });
    let three = start(&mut ws, Some("opencode"));
    assert_eq!(
        strip(&ws),
        [vec![t[0]], vec![coordinator], vec![codex], vec![three]]
    );
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[0]));
}

#[test]
fn closing_goes_to_the_card_then_the_group_then_the_next_main_tab() {
    let (mut ws, t) = workspace(2);
    let (a, b) = (open(&mut ws, true), open(&mut ws, true));
    run(
        &mut ws,
        SplitCard {
            tab_id: a,
            target_tab_id: t[0],
            edge: PaneDirection::Right,
        },
    );
    run(&mut ws, FocusTab { tab_id: b });
    // The strip is t0 a b | t1, the cards are t0 b | a.
    close(&mut ws, CloseTarget::Tab { tab_id: b });
    assert_eq!(
        ws.spaces[0].active_tab_id,
        Some(t[0]),
        "same card before the nearer tab"
    );
    close(&mut ws, CloseTarget::Tab { tab_id: t[0] });
    assert_eq!(ws.spaces[0].active_tab_id, Some(a), "same group");
    let c = open(&mut ws, true);
    run(&mut ws, FocusTab { tab_id: a });
    run(&mut ws, FocusTab { tab_id: t[1] });
    close(&mut ws, CloseTarget::Tab { tab_id: t[1] });
    assert_eq!(
        ws.spaces[0].active_tab_id,
        Some(a),
        "what the neighbour had in front, not {c}"
    );
}

#[test]
fn close_all_closes_one_main_tab_and_asks_as_a_single_close_does() {
    let (mut ws, t) = workspace(2);
    let sub = open(&mut ws, true);
    let all = CloseTarget::Group { tab_id: t[0] };
    let plan = ws.close_plan(all.clone(), POLICY, |_| true).unwrap();
    assert_eq!(plan.close_tab_ids, [t[0], sub]);
    assert_eq!(plan.busy_leaf_ids.len(), 2);
    assert!(plan.requires_confirmation());
    // A tab that joined after the question is not closed unasked.
    let mut later = ws.clone();
    open(&mut later, true);
    assert_eq!(
        later.apply_close(plan, POLICY, |_| true),
        Err(WorkspaceError::StaleClosePlan)
    );
    close(&mut ws, all);
    assert_eq!(strip(&ws), [vec![t[1]]]);
    assert_eq!(ws.spaces[0].active_tab_id, Some(t[1]));
    // The last tab of a Space stays, so its last main tab does too.
    open(&mut ws, true);
    let last = CloseTarget::Group { tab_id: t[1] };
    assert_eq!(
        ws.close_plan(last, POLICY, |_| false),
        Err(WorkspaceError::LastTab)
    );
}

#[test]
fn the_others_of_a_row_close_without_the_other_main_tabs() {
    let (mut ws, t) = workspace(2);
    let sub = open(&mut ws, true);
    let plan = |ws: &Workspace, anchor_id| {
        ws.close_plan(CloseTarget::OtherTabs { anchor_id }, POLICY, |_| false)
            .unwrap()
            .close_tab_ids
    };
    assert_eq!(plan(&ws, sub), [t[0]]);
    assert!(plan(&ws, t[1]).is_empty());
}

#[test]
fn a_page_sees_groups_of_its_tabs_with_its_own_in_front() {
    let (mut ws, t) = workspace(3);
    let (a, b) = (open(&mut ws, true), open(&mut ws, true));
    let space = &ws.spaces[0];
    let groups = space.groups(&[t[0], b, t[1]], Some(t[0]));
    assert_eq!(groups, [TabGroup::of(vec![t[0], b], t[0])]);
    assert!(
        space.groups(&[a, t[1]], None).is_empty(),
        "one tab is no group"
    );
}

/// Every tab is in exactly one main tab, whatever was done, and survives the disk.
#[test]
fn random_commands_keep_every_tab_in_one_main_tab() {
    for seed in 1..=60u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut next = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        let (mut ws, _) = workspace(1 + next(5));
        for step in 0..80 {
            let before: usize = ws.spaces.iter().map(|space| space.tabs.len()).sum();
            let ids: Vec<_> = ws.spaces.iter().flat_map(Space::tab_ids).collect();
            let (tab, other) = (ids[next(ids.len())], ids[next(ids.len())]);
            let space_id = ["a", "b"][next(2)].to_owned();
            let gap = next(8) as i32 - 1;
            let edge = if next(2) == 0 {
                TabEdge::Before
            } else {
                TabEdge::After
            };
            let side = [PaneDirection::Left, PaneDirection::Down][next(2)];
            let mut added = 0;
            let command = match next(12) {
                0 | 1 if ids.len() < 14 => Some(WorkspaceCommand::OpenTab {
                    space_id,
                    tab: shell(next(5) == 0),
                    activate: next(2) == 0,
                }),
                2 if ids.len() < 14 => Some(OpenWorkspace {
                    space_id,
                    cwd: None,
                }),
                3 => Some(FocusTab { tab_id: tab }),
                4 => Some(ReorderTabByGap { tab_id: tab, gap }),
                5 => Some(ReorderWorkspaceByGap { tab_id: tab, gap }),
                6 => Some(MoveTab {
                    tab_id: tab,
                    target_space_id: space_id,
                }),
                7 => Some(PlaceTab {
                    tab_id: tab,
                    target_tab_id: other,
                    edge,
                }),
                8 | 9 => Some(SplitCard {
                    tab_id: tab,
                    target_tab_id: other,
                    edge: side,
                }),
                10 => {
                    ws.place_agent_tab(tab, [None, Some("x"), Some("y")][next(3)])
                        .unwrap();
                    None
                }
                _ => {
                    let target = if next(3) == 0 {
                        CloseTarget::Group { tab_id: tab }
                    } else {
                        CloseTarget::Tab { tab_id: tab }
                    };
                    if let Ok(plan) = ws.close_plan(target, POLICY, |_| false) {
                        added -= plan.close_tab_ids.len() as i64;
                        ws.apply_close(plan, POLICY, |_| false).unwrap();
                    }
                    None
                }
            };
            if let Some(command) = command {
                if let Ok(Some(_)) = ws.apply(command, 0.0) {
                    added += 1;
                }
            }
            let now: usize = ws.spaces.iter().map(|space| space.tabs.len()).sum();
            assert_eq!(now as i64, before as i64 + added, "seed {seed} step {step}");
            let mut splits = HashSet::new();
            for space in &ws.spaces {
                let shown: Vec<_> = space
                    .main_tabs()
                    .into_iter()
                    .flat_map(|id| space.main_tab_members(id))
                    .collect();
                assert_eq!(shown, space.tab_ids(), "seed {seed} step {step}");
                for group in &space.tab_groups {
                    assert!(group.tabs.len() > 1 || group.agent.is_some());
                    assert!(group.tabs.contains(&group.active_tab_id));
                    if let Some(tree) = &group.layout {
                        let (mut tabs, mut own) = (HashSet::new(), HashSet::new());
                        assert!(tree.valid(&mut tabs, &mut own));
                        assert_eq!(tabs, group.tabs.iter().copied().collect());
                        assert!(tree.front().contains(&group.active_tab_id));
                        assert!(own
                            .iter()
                            .all(|id| splits.insert((space.meta.id.clone(), *id))));
                    }
                }
                if let Some(active) = space.active_tab_id {
                    assert_eq!(space.front_of(active), active);
                }
            }
        }
        // A Space out of use comes back on the tab saved at its last visit, also in its
        // group, so the file is stable from the first load on.
        let again = load_workspace(&save_workspace(&ws).unwrap()).unwrap();
        let bytes = save_workspace(&again).unwrap();
        assert_eq!(
            save_workspace(&load_workspace(&bytes).unwrap()).unwrap(),
            bytes,
            "seed {seed}"
        );
        assert_eq!(titles(&again), titles(&ws));
        assert_eq!(
            strip(&again).iter().map(Vec::len).collect::<Vec<_>>(),
            strip(&ws).iter().map(Vec::len).collect::<Vec<_>>()
        );
    }
}
