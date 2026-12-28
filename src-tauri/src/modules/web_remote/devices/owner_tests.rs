use super::*;

#[test]
fn set_spaces_cas_stale_epoch_rejected() {
    let store = DeviceStore::memory();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    let mut spaces = std::collections::BTreeSet::new();
    spaces.insert("sp-a".to_string());
    store
        .assign_checked(&info.id, before.grant_epoch, spaces.clone())
        .unwrap();
    let err = store
        .assign_checked(&info.id, before.grant_epoch, spaces)
        .unwrap_err();
    assert!(err.starts_with("stale_epoch:"), "{err}");
}

#[test]
fn set_spaces_bumps_epoch_and_old_scope_dies() {
    let store = DeviceStore::memory();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    let mut spaces = std::collections::BTreeSet::new();
    spaces.insert("sp-a".to_string());
    let assigned = store
        .assign_checked(&info.id, before.grant_epoch, spaces.clone())
        .unwrap();
    assert_eq!(assigned.grant_epoch, before.grant_epoch + 1);
    assert_eq!(assigned.space_ids, spaces);
    assert_eq!(
        store.scope_error(&info.id, before.grant_epoch, &before.space_ids),
        Some("grant_changed")
    );
    assert_eq!(
        store.scope_error(&info.id, assigned.grant_epoch, &assigned.space_ids),
        None
    );
}

#[test]
fn add_space_keeps_epoch_and_scope_alive() {
    let store = DeviceStore::memory();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    // grant an initial space so the session is assigned
    let mut initial = std::collections::BTreeSet::new();
    initial.insert("sp-0".to_string());
    store
        .assign_checked(&info.id, before.grant_epoch, initial.clone())
        .unwrap();
    let before = store.authenticate(&token).unwrap();
    store
        .add_space(&info.id, "sp-new", before.grant_epoch)
        .expect("add space");
    let after = store.authenticate(&token).unwrap();
    assert_eq!(after.grant_epoch, before.grant_epoch);
    assert!(after.space_ids.contains("sp-new"));
    // scope minted before the add still survives (subset).
    assert_eq!(
        store.scope_error(&info.id, before.grant_epoch, &initial),
        None
    );
}

#[test]
fn add_space_stale_epoch_rejected_and_list_unchanged() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add("phone");
    let err = store
        .add_space(&info.id, "sp-new", 0)
        .expect_err("stale epoch");
    assert!(err.starts_with("stale_epoch:"), "{err}");
    let device = store.inventory().into_iter().next().unwrap();
    assert!(!device.space_ids.contains("sp-new"));
}

#[test]
fn add_space_unknown_device_rejected() {
    let store = DeviceStore::memory();
    let err = store
        .add_space("missing", "sp-new", 1)
        .expect_err("unknown device");
    assert!(err.starts_with("unknown_device:"), "{err}");
}

#[test]
fn remove_space_keeps_epoch_and_access_to_space_gone() {
    let store = DeviceStore::memory();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    let mut initial = std::collections::BTreeSet::new();
    initial.insert("sp-0".to_string());
    initial.insert("sp-1".to_string());
    store
        .assign_checked(&info.id, before.grant_epoch, initial.clone())
        .unwrap();
    let before = store.authenticate(&token).unwrap();
    store
        .remove_space(&info.id, "sp-1", before.grant_epoch)
        .expect("remove space");
    let after = store.authenticate(&token).unwrap();
    assert_eq!(after.grant_epoch, before.grant_epoch);
    assert!(!after.space_ids.contains("sp-1"));
    // scope minted before removal stays alive for the deleting session, even
    // though access to the removed space disappears.
    let removed_scope: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::from(["sp-1".to_string()]);
    assert_eq!(
        store.scope_error(&info.id, before.grant_epoch, &removed_scope),
        None
    );
    // session still alive for remaining spaces.
    let remaining: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::from(["sp-0".to_string()]);
    assert_eq!(
        store.scope_error(&info.id, before.grant_epoch, &remaining),
        None
    );
}

#[test]
fn remove_space_stale_epoch_rejected_and_list_unchanged() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add("phone");
    let mut initial = std::collections::BTreeSet::new();
    initial.insert("sp-0".to_string());
    store.assign_checked(&info.id, 1, initial.clone()).unwrap();
    let err = store
        .remove_space(&info.id, "sp-0", 0)
        .expect_err("stale epoch");
    assert!(err.starts_with("stale_epoch:"), "{err}");
    let device = store.inventory().into_iter().next().unwrap();
    assert!(device.space_ids.contains("sp-0"));
}

#[test]
fn remove_space_unknown_device_rejected() {
    let store = DeviceStore::memory();
    let err = store
        .remove_space("missing", "sp-0", 1)
        .expect_err("unknown device");
    assert!(err.starts_with("unknown_device:"), "{err}");
}

#[test]
fn revoke_and_reduce_break_scope() {
    let store = DeviceStore::memory();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    let mut spaces = std::collections::BTreeSet::new();
    spaces.insert("sp-a".to_string());
    let assigned = store
        .assign_checked(&info.id, before.grant_epoch, spaces.clone())
        .unwrap();
    // revoke device entirely
    assert!(store.revoke(&info.id));
    assert_eq!(
        store.scope_error(&info.id, assigned.grant_epoch, &spaces),
        Some("unauthenticated")
    );
    // reduce: re-pair and revoke space
    let (info2, token2) = store.add("phone2");
    let before2 = store.authenticate(&token2).unwrap();
    let mut spaces2 = std::collections::BTreeSet::new();
    spaces2.insert("sp-a".to_string());
    let assigned2 = store
        .assign_checked(&info2.id, before2.grant_epoch, spaces2.clone())
        .unwrap();
    let mut reduced = spaces2.clone();
    reduced.clear();
    let reduced_assign = store
        .assign_checked(&info2.id, assigned2.grant_epoch, reduced.clone())
        .unwrap();
    assert_eq!(
        store.scope_error(&info2.id, assigned2.grant_epoch, &spaces2),
        Some("grant_changed")
    );
    let _ = (info, reduced_assign);
}

#[test]
fn adding_a_space_does_not_grant_another_restricted_device() {
    let store = DeviceStore::memory();
    let (d1, t1) = store.add("d1");
    let (d2, t2) = store.add("d2");
    let c1 = store.authenticate(&t1).unwrap();
    store
        .add_space(&d1.id, "sp-x", c1.grant_epoch)
        .expect("add");
    let c2 = store.authenticate(&t2).unwrap();
    assert!(!c2.space_ids.contains("sp-x"));
    let _ = d2;
}

#[test]
fn inventory_has_no_token_hash() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add("phone");
    let entries = store.inventory();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, info.id);
    let json = serde_json::to_value(&entries[0]).unwrap();
    let obj = json.as_object().unwrap();
    for key in ["tokenSha256", "token", "cookie"] {
        assert!(!obj.keys().any(|k| k.contains(key)), "{key} leaked");
    }
    assert!(obj.keys().all(|k| matches!(
        k.as_str(),
        "id" | "name"
            | "lastSeen"
            | "grant"
            | "grantEpoch"
            | "spaceIds"
            | "restrictedSpaces"
            | "orchestration"
    )));
}

fn granted_with_space(store: &DeviceStore, space: &str) -> (String, u64) {
    let (info, _token) = store.add_with_grant("phone", Grant::ALL);
    let spaces = std::collections::BTreeSet::from([space.to_string()]);
    let assigned = store
        .assign_checked(&info.id, 1, spaces)
        .expect("assign space");
    (info.id, assigned.grant_epoch)
}

#[test]
fn old_device_files_load_and_full_access_applies_without_a_stored_choice() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let old_json = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": true, "tabs": true, "app": true },
                "grantEpoch": 4,
                "spaceIds": ["sp-a"],
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
    fs::write(&path, old_json).unwrap();
    let store = DeviceStore::load(Some(path.clone()));
    let entry = store.inventory().into_iter().next().unwrap();
    assert_eq!(
        entry.orchestration,
        [("sp-a".to_string(), OrchestrationGrant::FULL_ACCESS)].into()
    );
    assert_eq!(
        store.orchestration_grant("dev1", 4, "sp-a"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
    assert!(store.set_space_ids(
        "dev1",
        std::collections::BTreeSet::from(["sp-a".to_string(), "sp-b".to_string()])
    ));
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("orchestration"), "{saved}");
}

#[test]
fn app_only_grant_is_full_access_on_every_entry_path() {
    let store = DeviceStore::memory();
    for (input, tabs) in [(false, false), (true, false), (false, true)] {
        let (info, _token) = store.add_with_grant_and_spaces(
            "phone",
            Grant {
                input,
                tabs,
                app: true,
            },
            ["sp-a".to_string()].into(),
        );
        assert_eq!(store.inventory()[0].grant, Grant::ALL);
        let grant = store
            .orchestration_grant(&info.id, 1, "sp-a")
            .expect("eligible device");
        assert_eq!(grant, OrchestrationGrant::FULL_ACCESS);
    }
}

#[test]
fn stored_app_only_grant_loads_as_full_without_rewriting_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let original = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": false, "tabs": false, "app": true },
                "grantEpoch": 4,
                "spaceIds": ["sp-a"],
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
    fs::write(&path, original).unwrap();
    let store = DeviceStore::load(Some(path.clone()));
    let entry = store.inventory().into_iter().next().unwrap();
    assert_eq!(entry.grant, Grant::ALL);
    assert_eq!(
        store.orchestration_grant("dev1", 4, "sp-a"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
    assert_eq!(store.orchestration_grant("dev1", 4, "sp-b"), None);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn update_with_app_only_gives_full_control_and_bumps_the_epoch() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add_with_grant("phone", Grant::default());
    let revisions = store.subscribe();
    assert!(store.update(
        &info.id,
        Grant {
            input: false,
            tabs: false,
            app: true
        }
    ));
    let device = snapshot(&store, &info.id);
    assert_eq!(device.grant, Grant::ALL);
    assert_eq!(device.grant_epoch, 2);
    assert!(revisions.has_changed().unwrap());

    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, target_epoch) = device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch,
            Grant {
                input: false,
                tabs: true,
                app: true
            },
        )
        .unwrap());
    let target = snapshot(&store, &target_id);
    assert_eq!(target.grant, Grant::ALL);
    assert_eq!(target.grant_epoch, target_epoch + 1);
}

#[test]
fn full_access_grants_all_nine_actions_in_assigned_spaces_only() {
    let store = DeviceStore::memory();
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let grant = store.orchestration_grant(&id, epoch, "sp-a").unwrap();
    assert!(grant.view && grant.manage && grant.approve);
    assert!(grant.assign && grant.takeover && grant.stop);
    assert!(grant.cli_decisions && grant.usage_read && grant.usage_quota);
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-b"), None);
    assert_eq!(
        store.inventory()[0].orchestration,
        [("sp-a".to_string(), grant)].into()
    );

    let (watcher, _token) =
        store.add_with_grant_and_spaces("watcher", Grant::default(), ["sp-a".to_string()].into());
    assert_eq!(store.orchestration_grant(&watcher.id, 1, "sp-a"), None);
}

#[test]
fn full_access_on_a_windowless_host_stays_within_assigned_spaces() {
    let store = DeviceStore::memory();
    let (info, token) =
        store.add_with_grant_and_spaces("full", Grant::ALL, ["sp-a".to_string()].into());
    let epoch = store.authenticate(&token).unwrap().grant_epoch;
    let entry = store.inventory().into_iter().next().unwrap();
    assert_eq!(
        store.orchestration_grant(&info.id, epoch, "sp-a"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
    assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), None);
    assert_eq!(
        entry.space_ids,
        std::collections::BTreeSet::from(["sp-a".to_string()])
    );
    assert!(!entry.orchestration.contains_key("sp-b"));
}

#[test]
fn losing_app_or_the_space_ends_the_automatic_permission_at_once() {
    let store = DeviceStore::memory();
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let revisions = store.subscribe();
    // Turning Type or Tabs off keeps App's full control, so nothing changes.
    for grant in [
        Grant {
            input: false,
            tabs: true,
            app: true,
        },
        Grant {
            input: true,
            tabs: false,
            app: true,
        },
    ] {
        assert!(store.update(&id, grant));
        let device = snapshot(&store, &id);
        assert_eq!(device.grant, Grant::ALL);
        assert_eq!(device.grant_epoch, epoch);
        assert_eq!(
            store.orchestration_grant(&id, epoch, "sp-a"),
            Some(OrchestrationGrant::FULL_ACCESS)
        );
    }
    assert!(!revisions.has_changed().unwrap());
    assert!(store.update(
        &id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    assert!(revisions.has_changed().unwrap());
    // A connected page still holds the old epoch.
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), None);
    assert!(store.inventory()[0].orchestration.is_empty());

    let store = DeviceStore::memory();
    let (id, epoch) = granted_with_space(&store, "sp-a");
    store.remove_space(&id, "sp-a", epoch).unwrap();
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    store.add_space(&id, "sp-a", epoch).unwrap();
    assert!(store.set_space_ids(&id, Default::default()));
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), None);
}

#[test]
fn lowering_full_to_input_and_tabs_removes_the_new_rights_at_the_next_request() {
    let store = DeviceStore::memory();
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let before = store.orchestration_grant(&id, epoch, "sp-a").unwrap();
    assert!(before.cli_decisions && before.usage_read && before.usage_quota);
    assert!(store.update(
        &id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    let now = store.orchestration_grant(&id, epoch + 1, "sp-a");
    assert_eq!(now, None);
    assert!(store.inventory()[0].orchestration.is_empty());
}

#[test]
fn explicit_all_off_is_stored_and_beats_full_access() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (id, epoch) = granted_with_space(&store, "sp-a");
    store
        .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
        .unwrap();
    let off = Some(OrchestrationGrant::default());
    assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), off);

    let store = DeviceStore::load(Some(path));
    assert_eq!(store.orchestration_grant(&id, epoch + 1, "sp-a"), off);
    assert!(store.inventory()[0].orchestration.is_empty());
    // The choice outlives losing the app grant and the Space.
    assert!(store.update(&id, Grant::default()));
    assert!(store.update(&id, Grant::ALL));
    assert_eq!(store.orchestration_grant(&id, epoch + 3, "sp-a"), off);
    assert!(store.set_space_ids(&id, Default::default()));
    assert!(store.set_space_ids(&id, ["sp-a".to_string()].into()));
    assert_eq!(store.orchestration_grant(&id, epoch + 5, "sp-a"), off);
}

#[test]
fn stored_explicit_grants_keep_their_values_under_full_access() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    fs::write(
        &path,
        r#"{"version":1,"devices":[{"id":"dev1","name":"p","tokenSha256":"x",
                "grant":{"input":true,"tabs":true,"app":true},"grantEpoch":4,
                "spaceIds":["sp-a","sp-b"],"orchestration":{"sp-a":{"view":true}},
                "createdAt":1,"lastSeen":2}]}"#,
    )
    .unwrap();
    let store = DeviceStore::load(Some(path));
    let view = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    assert_eq!(store.orchestration_grant("dev1", 4, "sp-a"), Some(view));
    assert_eq!(
        store.orchestration_grant("dev1", 4, "sp-b"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
}

#[test]
fn orchestration_write_requires_app_paired_device_and_assigned_space() {
    let store = DeviceStore::memory();
    let (no_app, _token) = store.add_with_grant(
        "phone",
        Grant {
            input: true,
            tabs: true,
            app: false,
        },
    );
    let spaces = std::collections::BTreeSet::from(["sp-a".to_string()]);
    let assigned = store.assign_checked(&no_app.id, 1, spaces).unwrap();
    let err = store
        .set_orchestration_grant(
            &no_app.id,
            assigned.grant_epoch,
            "sp-a",
            OrchestrationGrant::default(),
        )
        .unwrap_err();
    assert!(err.starts_with("app_required:"), "{err}");
    assert_eq!(
        store.orchestration_grant(&no_app.id, assigned.grant_epoch, "sp-a"),
        None
    );

    let (id, epoch) = granted_with_space(&store, "sp-a");
    let err = store
        .set_orchestration_grant(
            &id,
            epoch,
            "sp-other",
            OrchestrationGrant {
                view: true,
                ..OrchestrationGrant::default()
            },
        )
        .unwrap_err();
    assert!(err.starts_with("space_not_assigned:"), "{err}");
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-other"), None);
    let err = store
        .set_orchestration_grant("missing", epoch, "sp-a", OrchestrationGrant::default())
        .unwrap_err();
    assert!(err.starts_with("unknown_device:"), "{err}");
}

#[test]
fn set_orchestration_grant_rotates_epoch_persists_and_notifies() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let revisions = store.subscribe();
    let grant = OrchestrationGrant {
        view: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&id, epoch, "sp-a", grant)
        .expect("set grant");
    assert!(revisions.has_changed().unwrap());
    let next_epoch = epoch + 1;
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    assert_eq!(
        store.orchestration_grant(&id, next_epoch, "sp-a"),
        Some(grant)
    );
    let err = store
        .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
        .unwrap_err();
    assert!(err.starts_with("stale_epoch:"), "{err}");

    let reloaded = DeviceStore::load(Some(path));
    assert_eq!(reloaded.orchestration_grant(&id, epoch, "sp-a"), None);
    assert_eq!(
        reloaded.orchestration_grant(&id, next_epoch, "sp-a"),
        Some(grant)
    );
    let entry = reloaded.inventory().into_iter().next().unwrap();
    assert_eq!(entry.orchestration.get("sp-a"), Some(&grant));
}

#[test]
fn set_orchestration_grant_persist_failure_leaves_state_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (id, epoch) = granted_with_space(&store, "sp-a");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let revisions = store.subscribe();
    let err = store
        .set_orchestration_grant(
            &id,
            epoch,
            "sp-a",
            OrchestrationGrant {
                view: true,
                ..OrchestrationGrant::default()
            },
        )
        .unwrap_err();
    assert!(err.to_lowercase().contains("persist"), "{err}");
    assert!(!revisions.has_changed().unwrap());
    assert_eq!(
        store.orchestration_grant(&id, epoch, "sp-a"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
}

#[test]
fn revoking_grants_and_disabling_app_clears_and_never_restores() {
    let store = DeviceStore::memory();
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let grant = OrchestrationGrant {
        view: true,
        assign: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&id, epoch, "sp-a", grant)
        .unwrap();
    let epoch = epoch + 1;

    store
        .set_orchestration_grant(&id, epoch, "sp-a", OrchestrationGrant::default())
        .unwrap();
    let epoch = epoch + 1;
    assert_eq!(
        store.orchestration_grant(&id, epoch, "sp-a"),
        Some(OrchestrationGrant::default())
    );
    assert!(store
        .inventory()
        .into_iter()
        .next()
        .unwrap()
        .orchestration
        .is_empty());

    store
        .set_orchestration_grant(&id, epoch, "sp-a", grant)
        .unwrap();
    let disabled = Grant {
        input: true,
        tabs: true,
        app: false,
    };
    assert!(store
        .update_checked(&id, disabled, &Default::default())
        .unwrap());
    let entry = store.inventory().into_iter().next().unwrap();
    let epoch = entry.grant_epoch;
    assert!(entry.orchestration.is_empty());
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);

    assert!(store
        .update_checked(&id, Grant::ALL, &Default::default())
        .unwrap());
    let entry = store.inventory().into_iter().next().unwrap();
    let epoch = entry.grant_epoch;
    assert!(entry.orchestration.is_empty());
    assert_eq!(
        store.orchestration_grant(&id, epoch, "sp-a"),
        Some(OrchestrationGrant::default())
    );

    assert!(store.revoke(&id));
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
}

#[test]
fn orchestration_grants_are_separate_per_permission_space_and_device() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add_with_grant("phone", Grant::ALL);
    let spaces = std::collections::BTreeSet::from(["sp-a".to_string(), "sp-b".to_string()]);
    let assigned = store.assign_checked(&info.id, 1, spaces).unwrap();
    let epoch = assigned.grant_epoch;
    let a = OrchestrationGrant {
        view: true,
        manage: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&info.id, epoch, "sp-a", a)
        .unwrap();
    let epoch = epoch + 1;
    let b = OrchestrationGrant {
        approve: true,
        takeover: true,
        assign: true,
        stop: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&info.id, epoch, "sp-b", b)
        .unwrap();
    let epoch = epoch + 1;
    assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-a"), Some(a));
    assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), Some(b));

    let (other, _token2) = store.add_with_grant("tablet", Grant::ALL);
    let other_assigned = store
        .assign_checked(
            &other.id,
            1,
            std::collections::BTreeSet::from(["sp-a".to_string()]),
        )
        .unwrap();
    assert_eq!(
        store.orchestration_grant(&other.id, other_assigned.grant_epoch, "sp-a"),
        Some(OrchestrationGrant::FULL_ACCESS)
    );
}

#[test]
fn narrowing_scope_clears_grants_and_adding_back_never_restores() {
    let store = DeviceStore::memory();
    let (info, _token) = store.add_with_grant("phone", Grant::ALL);
    let spaces = std::collections::BTreeSet::from(["sp-a".to_string(), "sp-b".to_string()]);
    let assigned = store.assign_checked(&info.id, 1, spaces).unwrap();
    let epoch = assigned.grant_epoch;
    let grant_a = OrchestrationGrant {
        view: true,
        manage: true,
        ..OrchestrationGrant::default()
    };
    let grant_b = OrchestrationGrant {
        approve: true,
        stop: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&info.id, epoch, "sp-a", grant_a)
        .unwrap();
    let epoch = epoch + 1;
    store
        .set_orchestration_grant(&info.id, epoch, "sp-b", grant_b)
        .unwrap();
    let epoch = epoch + 1;

    let narrowed = store
        .assign_checked(
            &info.id,
            epoch,
            std::collections::BTreeSet::from(["sp-a".to_string()]),
        )
        .unwrap();
    let epoch = narrowed.grant_epoch;
    assert_eq!(
        store.orchestration_grant(&info.id, epoch, "sp-a"),
        Some(grant_a)
    );
    assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-b"), None);
    let entry = store.inventory().into_iter().next().unwrap();
    assert_eq!(entry.orchestration.len(), 1);

    store.add_space(&info.id, "sp-b", epoch).unwrap();
    assert_eq!(
        store.orchestration_grant(&info.id, epoch, "sp-b"),
        Some(OrchestrationGrant::default())
    );

    store.remove_space(&info.id, "sp-a", epoch).unwrap();
    assert_eq!(store.orchestration_grant(&info.id, epoch, "sp-a"), None);
    store.add_space(&info.id, "sp-a", epoch).unwrap();
    assert_eq!(
        store.orchestration_grant(&info.id, epoch, "sp-a"),
        Some(OrchestrationGrant::default())
    );
    let entry = store.inventory().into_iter().next().unwrap();
    assert!(entry.orchestration.is_empty());
}

#[test]
fn orchestration_grant_serde_defaults_missing_and_rejects_unknown_fields() {
    let parsed: OrchestrationGrant = serde_json::from_str(r#"{"view":true,"stop":true}"#).unwrap();
    assert_eq!(
        parsed,
        OrchestrationGrant {
            view: true,
            stop: true,
            ..OrchestrationGrant::default()
        }
    );
    assert!(serde_json::from_str::<OrchestrationGrant>(r#"{"input":true}"#).is_err());
    let json = serde_json::to_value(OrchestrationGrant {
        takeover: true,
        ..OrchestrationGrant::default()
    })
    .unwrap();
    assert_eq!(json["takeover"], true);
    assert_eq!(json["view"], false);
    assert_eq!(json["cliDecisions"], false);
}

#[test]
fn legacy_orchestration_grant_without_cli_decisions_defaults_false() {
    let parsed: OrchestrationGrant =
        serde_json::from_str(r#"{"view":true,"assign":true,"stop":true}"#).unwrap();
    assert!(!parsed.cli_decisions);
    assert_eq!(
        parsed,
        OrchestrationGrant {
            view: true,
            assign: true,
            stop: true,
            ..OrchestrationGrant::default()
        }
    );
}

#[test]
fn usage_grants_default_false_persist_and_revoke() {
    let parsed: OrchestrationGrant =
        serde_json::from_str(r#"{"usageRead":true,"usageQuota":true}"#).unwrap();
    assert!(parsed.usage_read && parsed.usage_quota);
    assert!(!parsed.view && !parsed.manage && !parsed.stop);
    assert!(serde_json::from_str::<OrchestrationGrant>(r#"{"usageRead":true,"bogus":1}"#).is_err());
    let json = serde_json::to_value(OrchestrationGrant {
        usage_read: true,
        usage_quota: true,
        ..OrchestrationGrant::default()
    })
    .unwrap();
    assert_eq!(json["usageRead"], true);
    assert_eq!(json["usageQuota"], true);
    assert_eq!(json["cliDecisions"], false);

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let grant = OrchestrationGrant {
        usage_read: true,
        usage_quota: true,
        ..OrchestrationGrant::default()
    };
    store
        .set_orchestration_grant(&id, epoch, "sp-a", grant)
        .unwrap();
    let reloaded = DeviceStore::load(Some(path.clone()));
    let entry = reloaded.inventory().into_iter().next().unwrap();
    let epoch = entry.grant_epoch;
    assert_eq!(
        reloaded.orchestration_grant(&id, epoch, "sp-a"),
        Some(grant)
    );

    reloaded
        .set_orchestration_grant(
            &id,
            epoch,
            "sp-a",
            OrchestrationGrant {
                usage_read: true,
                ..OrchestrationGrant::default()
            },
        )
        .unwrap();
    let entry = reloaded.inventory().into_iter().next().unwrap();
    let epoch = entry.grant_epoch;
    assert_eq!(
        reloaded
            .orchestration_grant(&id, epoch, "sp-a")
            .map(|g| (g.usage_read, g.usage_quota)),
        Some((true, false))
    );
    assert!(reloaded.revoke(&id));
    assert_eq!(reloaded.orchestration_grant(&id, epoch, "sp-a"), None);
}

#[test]
fn cli_decisions_only_bit_persists_with_existing_cas() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (id, epoch) = granted_with_space(&store, "sp-a");
    let grant = OrchestrationGrant {
        cli_decisions: true,
        ..OrchestrationGrant::default()
    };
    assert!(!grant.approve);
    store
        .set_orchestration_grant(&id, epoch, "sp-a", grant)
        .expect("set grant");
    let next_epoch = epoch + 1;
    assert_eq!(store.orchestration_grant(&id, epoch, "sp-a"), None);
    assert_eq!(
        store.orchestration_grant(&id, next_epoch, "sp-a"),
        Some(grant)
    );
    let reloaded = DeviceStore::load(Some(path));
    let entry = reloaded.inventory().into_iter().next().unwrap();
    assert_eq!(entry.orchestration.get("sp-a"), Some(&grant));
    assert!(entry.orchestration.get("sp-a").unwrap().cli_decisions);
    assert!(!entry.orchestration.get("sp-a").unwrap().approve);
}

fn full_caller(store: &DeviceStore, spaces: &[&str]) -> (String, u64) {
    let set: std::collections::BTreeSet<String> =
        spaces.iter().map(|space| space.to_string()).collect();
    let (info, token) = store.add_with_grant_and_spaces("full", Grant::ALL, set);
    let caller = store.authenticate(&token).expect("paired");
    (info.id, caller.grant_epoch)
}

fn device_with_spaces(
    store: &DeviceStore,
    name: &str,
    grant: Grant,
    spaces: &[&str],
) -> (String, u64) {
    let set: std::collections::BTreeSet<String> =
        spaces.iter().map(|space| space.to_string()).collect();
    let (info, token) = store.add_with_grant_and_spaces(name, grant, set);
    let caller = store.authenticate(&token).expect("paired");
    (info.id, caller.grant_epoch)
}

fn snapshot(store: &DeviceStore, id: &str) -> Device {
    store
        .devices
        .lock()
        .unwrap()
        .iter()
        .find(|device| device.id == id)
        .cloned()
        .expect("paired device")
}

#[test]
fn browser_inventory_filters_to_the_callers_spaces() {
    let store = DeviceStore::memory();
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, _) = device_with_spaces(&store, "tablet", Grant::ALL, &["s1", "s2"]);
    let rows = store.browser_inventory(&caller_id, caller_epoch).unwrap();
    let target = rows.iter().find(|row| row.id == target_id).unwrap();
    assert_eq!(
        target.space_ids,
        std::collections::BTreeSet::from(["s1".to_string()])
    );
    assert!(target.orchestration.keys().all(|space| space == "s1"));
    let json = serde_json::to_value(target).unwrap();
    assert!(json.get("tokenSha256").is_none());

    let (watch, watch_epoch) = device_with_spaces(
        &store,
        "watch",
        Grant {
            input: false,
            tabs: true,
            app: false,
        },
        &["s1"],
    );
    assert!(store.browser_inventory(&watch, watch_epoch).is_err());
    assert!(store
        .browser_inventory(&caller_id, caller_epoch + 1)
        .is_err());
}

#[test]
fn browser_writes_refuse_non_full_stale_and_self_targets() {
    let store = DeviceStore::memory();
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, target_epoch) = device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
    for grant in [
        Grant {
            input: false,
            tabs: true,
            app: false,
        },
        Grant {
            input: true,
            tabs: false,
            app: false,
        },
        Grant {
            input: false,
            tabs: false,
            app: false,
        },
    ] {
        let (weak, weak_epoch) = device_with_spaces(&store, "weak", grant, &["s1"]);
        assert!(store
            .browser_update_checked(&weak, weak_epoch, &target_id, target_epoch, Grant::ALL)
            .is_err());
        assert!(store
            .browser_revoke_checked(&weak, weak_epoch, &target_id)
            .is_err());
        assert!(store
            .browser_set_spaces(
                &weak,
                weak_epoch,
                &target_id,
                target_epoch,
                std::collections::BTreeSet::from(["s1".to_string()]),
                false,
            )
            .is_err());
        assert!(store
            .browser_set_orchestration_grant(
                &weak,
                weak_epoch,
                &target_id,
                target_epoch,
                "s1",
                OrchestrationGrant {
                    view: true,
                    ..Default::default()
                },
            )
            .is_err());
        assert!(store.browser_inventory(&weak, weak_epoch).is_err());
    }
    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &caller_id,
            caller_epoch,
            Grant::default()
        )
        .is_err());
    assert!(store
        .browser_revoke_checked(&caller_id, caller_epoch, &caller_id)
        .is_err());
    assert!(store
        .browser_set_spaces(
            &caller_id,
            caller_epoch,
            &caller_id,
            caller_epoch,
            Default::default(),
            false,
        )
        .is_err());
    assert!(store
        .browser_set_orchestration_grant(
            &caller_id,
            caller_epoch,
            &caller_id,
            caller_epoch,
            "s1",
            OrchestrationGrant::default(),
        )
        .is_err());
    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch + 1,
            &target_id,
            target_epoch,
            Grant::ALL
        )
        .is_err());
}

#[test]
fn browser_can_lower_raise_and_revoke_another_device() {
    let store = DeviceStore::memory();
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, target_epoch) = device_with_spaces(&store, "tablet", Grant::ALL, &["s1"]);

    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch,
            Grant {
                input: true,
                tabs: false,
                app: false
            },
        )
        .unwrap());
    assert_eq!(
        snapshot(&store, &target_id).grant,
        Grant {
            input: true,
            tabs: false,
            app: false
        }
    );
    let lowered_epoch = snapshot(&store, &target_id).grant_epoch;
    assert!(lowered_epoch > target_epoch);

    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            lowered_epoch,
            Grant::ALL
        )
        .unwrap());
    assert_eq!(snapshot(&store, &target_id).grant, Grant::ALL);
    assert!(store
        .browser_revoke_checked(&caller_id, caller_epoch, &target_id)
        .unwrap());
    assert!(!store.contains(&target_id));
}

#[test]
fn browser_update_checks_the_target_epoch_before_saving() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, target_epoch) = device_with_spaces(&store, "tablet", Grant::ALL, &["s1"]);
    let saved = fs::read_to_string(&path).unwrap();
    let err = store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch - 1,
            Grant::default(),
        )
        .unwrap_err();
    assert!(err.starts_with("stale_epoch:"), "{err}");
    let target = snapshot(&store, &target_id);
    assert_eq!(target.grant, Grant::ALL);
    assert_eq!(target.grant_epoch, target_epoch);
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);

    assert!(store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch,
            Grant::default(),
        )
        .unwrap());
    let target = snapshot(&store, &target_id);
    assert_eq!(target.grant, Grant::default());
    assert_eq!(target.grant_epoch, target_epoch + 1);
    let err = store
        .browser_update_checked(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch,
            Grant::default(),
        )
        .unwrap_err();
    assert!(err.starts_with("stale_epoch:"), "{err}");
}

#[test]
fn browser_spaces_stay_within_caller_and_keep_hidden_spaces() {
    let store = DeviceStore::memory();
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let (target_id, target_epoch) =
        device_with_spaces(&store, "tablet", Grant::ALL, &["s1", "hidden"]);
    let assignment = store
        .browser_set_spaces(
            &caller_id,
            caller_epoch,
            &target_id,
            target_epoch,
            std::collections::BTreeSet::from(["s1".to_string()]),
            false,
        )
        .unwrap();
    assert_eq!(
        snapshot(&store, &target_id).space_ids,
        std::collections::BTreeSet::from(["s1".to_string(), "hidden".to_string()])
    );
    assert_eq!(
        assignment.space_ids,
        std::collections::BTreeSet::from(["s1".to_string()])
    );

    let err = store
        .browser_set_spaces(
            &caller_id,
            caller_epoch,
            &target_id,
            assignment.grant_epoch,
            std::collections::BTreeSet::from(["s1".to_string(), "s2".to_string()]),
            false,
        )
        .unwrap_err();
    assert!(err.contains("space"), "{err}");
}

#[test]
fn all_spaces_is_the_default_and_action_grants_keep_explicit_limits() {
    let store = DeviceStore::memory();
    let all = std::collections::BTreeSet::from(["s1".to_owned(), "s2".to_owned()]);
    let (phone, _) = store.add_first_full("phone", false, all.clone());
    let (tablet, _) = device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);
    assert_eq!(snapshot(&store, &phone.id).space_ids, all);
    store.update_checked(&phone.id, Grant::ALL, &all).unwrap();
    store.update_checked(&tablet, Grant::ALL, &all).unwrap();
    assert_eq!(snapshot(&store, &phone.id).space_ids, all);
    assert_eq!(
        snapshot(&store, &tablet).space_ids,
        ["s1".to_owned()].into()
    );

    let (caller, epoch) = full_caller(&store, &["s1"]);
    let (phone, phone_epoch) = device_with_spaces(&store, "empty", Grant::default(), &[]);
    store
        .browser_update_checked(&caller, epoch, &phone, phone_epoch, Grant::ALL)
        .unwrap();
    assert!(snapshot(&store, &phone).space_ids.is_empty());

    // In a Space where the giver may only look, the device may only look too.
    let (tab, tab_epoch) = device_with_spaces(&store, "tab", Grant::default(), &["s1"]);
    let look = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    store
        .set_orchestration_grant(&caller, epoch, "s1", look)
        .unwrap();
    let epoch = snapshot(&store, &caller).grant_epoch;
    store
        .browser_update_checked(&caller, epoch, &tab, tab_epoch, Grant::ALL)
        .unwrap();
    assert_eq!(
        snapshot(&store, &tab).effective_orchestration("s1"),
        Some(look)
    );
}

#[test]
fn browser_raising_to_full_is_capped_by_callers_orchestration() {
    let store = DeviceStore::memory();
    let (caller_id, caller_epoch) = full_caller(&store, &["s1"]);
    let off = OrchestrationGrant::default();
    store
        .set_orchestration_grant(&caller_id, caller_epoch, "s1", off)
        .unwrap();
    let caller = snapshot(&store, &caller_id);
    let (target_id, target_epoch) = device_with_spaces(&store, "tablet", Grant::default(), &["s1"]);

    let err = store
        .browser_set_orchestration_grant(
            &caller_id,
            caller.grant_epoch,
            &target_id,
            snapshot(&store, &target_id).grant_epoch,
            "s1",
            OrchestrationGrant {
                view: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(err.contains("orchestration"), "{err}");

    assert!(store
        .browser_update_checked(
            &caller_id,
            caller.grant_epoch,
            &target_id,
            target_epoch,
            Grant::ALL
        )
        .unwrap());
    let target = snapshot(&store, &target_id);
    assert_eq!(
        store.orchestration_grant(&target_id, target.grant_epoch, "s1"),
        Some(off),
        "automatic full access must be capped as an explicit choice"
    );
}

#[test]
fn two_full_devices_cannot_raise_each_other() {
    let store = DeviceStore::memory();
    let (a_id, a_epoch) = full_caller(&store, &["s1"]);
    let (b_id, b_epoch) = device_with_spaces(&store, "full-b", Grant::ALL, &["s1"]);
    let off = OrchestrationGrant::default();
    store
        .set_orchestration_grant(&a_id, a_epoch, "s1", off)
        .unwrap();
    store
        .set_orchestration_grant(&b_id, b_epoch, "s1", off)
        .unwrap();
    let a = snapshot(&store, &a_id);
    let b = snapshot(&store, &b_id);

    let err = store
        .browser_set_orchestration_grant(
            &a_id,
            a.grant_epoch,
            &b_id,
            b.grant_epoch,
            "s1",
            OrchestrationGrant {
                view: true,
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(err.contains("orchestration"), "{err}");
    assert!(store
        .browser_update_checked(&a_id, a.grant_epoch, &b_id, b_epoch + 1, Grant::default())
        .unwrap());
    let b_after_lower = snapshot(&store, &b_id);
    assert!(store
        .browser_update_checked(
            &a_id,
            a.grant_epoch,
            &b_id,
            b_after_lower.grant_epoch,
            Grant::ALL
        )
        .unwrap());
    let b = snapshot(&store, &b_id);
    assert_eq!(
        store.orchestration_grant(&b_id, b.grant_epoch, "s1"),
        Some(off)
    );
    assert!(b.grant_epoch > b_after_lower.grant_epoch);
}

#[test]
fn a_full_pairing_code_is_marked_once_and_desktop_codes_are_not() {
    let pairing = Pairing::default();
    let full = pairing.start_full();
    assert_eq!(pairing.consume(&full, true), Ok(true));
    assert_eq!(pairing.consume(&full, true), Err(PairError::NotStarted));
    let desktop = pairing.start();
    assert_eq!(pairing.consume(&desktop, true), Ok(false));
}

#[test]
fn coordinator_terminal_input_requires_current_grant_in_this_space() {
    let store = DeviceStore::memory();
    let (info, _) = store.add("view only");
    let assigned = store
        .assign_checked(&info.id, 1, ["a".into()].into())
        .unwrap();
    assert!(!store.terminal_input(&info.id, assigned.grant_epoch, "a"));
    let (id, epoch) = granted_with_space(&store, "a");
    assert!(store.terminal_input(&id, epoch, "a"));
    assert!(!store.terminal_input(&id, epoch, "b"));
    assert!(!store.terminal_input(&id, epoch - 1, "a"));
    assert!(store.revoke(&id));
    assert!(!store.terminal_input(&id, epoch, "a"));
}
