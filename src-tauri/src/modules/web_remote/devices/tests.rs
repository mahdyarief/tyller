use super::*;

fn store() -> DeviceStore {
    DeviceStore::memory()
}

#[test]
fn a_new_device_can_only_watch_until_granted() {
    let store = store();
    let (info, token) = store.add("phone");
    assert_eq!(info.grant, Grant::default());
    let caller = store.authenticate(&token).expect("paired");
    assert_eq!(caller.name, "phone");
    assert!(!caller.grant.input);
    assert!(!caller.grant.tabs);
    assert!(!caller.grant.app);
    assert!(store.authenticate("not-the-token").is_none());

    assert!(store.update(
        &info.id,
        Grant {
            input: true,
            tabs: false,
            app: false,
        }
    ));
    assert!(store.authenticate(&token).unwrap().grant.input);
    assert!(!store.authenticate(&token).unwrap().grant.tabs);
    assert!(!store.authenticate(&token).unwrap().grant.app);
}

#[test]
fn app_grant_defaults_false_and_loads_from_old_device_files() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let old_json = r#"{
            "version": 1,
            "devices": [{
                "id": "dev1",
                "name": "old-phone",
                "tokenSha256": "deadbeef",
                "grant": { "input": true, "tabs": true },
                "createdAt": 1,
                "lastSeen": 2
            }]
        }"#;
    fs::write(&path, old_json).unwrap();
    let store = DeviceStore::load(Some(path));
    let list = store.list();
    assert_eq!(list.len(), 1);
    assert!(list[0].grant.input);
    assert!(list[0].grant.tabs);
    assert!(!list[0].grant.app);
    assert!(!store.has_app("dev1"));

    let revisions = store.subscribe();
    assert!(store.update(
        "dev1",
        Grant {
            input: true,
            tabs: true,
            app: true,
        }
    ));
    assert!(store.has_app("dev1"));
    assert!(revisions.has_changed().unwrap());
}

#[test]
fn revoking_a_device_invalidates_its_token_and_opens_a_revision() {
    let store = store();
    let (info, token) = store.add("phone");
    let revisions = store.subscribe();
    assert!(store.authenticate(&token).is_some());
    assert!(store.revoke(&info.id));
    assert!(store.authenticate(&token).is_none());
    assert!(store.list().is_empty());
    assert!(revisions.has_changed().unwrap());
    assert!(!store.revoke(&info.id), "revoking twice is a no-op");
}

#[test]
fn the_saved_list_reloads_with_hashed_tokens_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (info, token) = store.add("laptop");
    let reloaded = DeviceStore::load(Some(path.clone()));
    assert_eq!(reloaded.list().len(), 1);
    assert!(reloaded.authenticate(&token).is_some());
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains(&token), "the plain token is never stored");
    assert!(saved.contains(&info.id));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_pairing_code_works_once_and_expires() {
    let pairing = Pairing::default();
    let code = pairing.start();
    assert_eq!(code.len(), CODE_LEN);
    assert!(code.chars().all(|c| CODE_ALPHABET.contains(&(c as u8))));
    assert_eq!(pairing.consume(&code.to_ascii_lowercase(), true), Ok(false));
    assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));

    let code = pairing.start();
    pairing.expire();
    assert_eq!(pairing.consume(&code, true), Err(PairError::Expired));
    assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));
}

#[test]
fn five_wrong_attempts_end_the_pairing() {
    let pairing = Pairing::default();
    let code = pairing.start();
    for _ in 0..PAIRING_ATTEMPTS {
        assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
    }
    assert_eq!(pairing.consume(&code, true), Err(PairError::TooManyAttempts));
    assert_eq!(pairing.consume(&code, true), Err(PairError::NotStarted));
}

#[test]
fn wrong_attempts_count_across_all_codes_and_end_them_all() {
    let pairing = Pairing::default();
    let first = pairing.start();
    let second = pairing.start();
    for _ in 0..PAIRING_ATTEMPTS {
        assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
    }
    assert_eq!(pairing.consume(&first, true), Err(PairError::TooManyAttempts));
    assert_eq!(pairing.consume(&second, true), Err(PairError::NotStarted));
}

#[test]
fn a_new_code_leaves_the_earlier_ones_working_so_several_devices_can_pair() {
    let pairing = Pairing::default();
    let laptop = pairing.start();
    let phone = pairing.start();
    assert_ne!(laptop, phone);
    assert_eq!(pairing.consume(&laptop, true), Ok(false));
    assert_eq!(pairing.consume(&phone, true), Ok(false));
    assert_eq!(pairing.consume(&phone, true), Err(PairError::NotStarted));
}

#[test]
fn only_the_newest_codes_stay_open() {
    let pairing = Pairing::default();
    let oldest = pairing.start();
    let newer: Vec<String> = (0..PAIRING_OPEN_CODES).map(|_| pairing.start()).collect();
    assert_eq!(pairing.consume(&oldest, true), Err(PairError::Wrong));
    for code in &newer {
        assert_eq!(pairing.consume(code, true), Ok(false));
    }
}

#[test]
fn a_new_code_resets_the_wrong_attempts() {
    let pairing = Pairing::default();
    pairing.start();
    for _ in 0..PAIRING_ATTEMPTS - 1 {
        assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
    }
    let code = pairing.start();
    assert_eq!(pairing.consume("AAAAAA", true), Err(PairError::Wrong));
    assert_eq!(pairing.consume(&code, true), Ok(false));
}

#[test]
fn typed_codes_ignore_case_spaces_and_dashes() {
    let pairing = Pairing::default();
    let code = pairing.start();
    let typed = format!("{} - {}", &code[..3], &code[3..]).to_ascii_lowercase();
    assert_eq!(pairing.consume(&typed, true), Ok(false));
}

#[test]
fn a_seeded_mixed_alphanumeric_code_pairs_once() {
    let pairing = Pairing::default();
    assert!(pairing.seed("ab39xk"));
    assert_eq!(pairing.consume("AB39XK", true), Ok(false));
    assert_eq!(pairing.consume("AB39XK", true), Err(PairError::NotStarted));
}

#[test]
fn a_seeded_code_survives_new_desktop_codes() {
    let pairing = Pairing::default();
    assert!(pairing.seed("AB39XK"));
    for _ in 0..PAIRING_OPEN_CODES + 2 {
        pairing.start();
    }
    assert_eq!(pairing.consume("ab39xk", true), Ok(false));
}

#[test]
fn seeding_refuses_codes_outside_the_server_alphabet() {
    let pairing = Pairing::default();
    assert!(!pairing.seed("AB39X")); // too short
    assert!(!pairing.seed("AB39XK7")); // 7 chars: refused, never silently truncated
    assert!(!pairing.seed("AIO012")); // I/O/0/1 never issued; normalize drops them
    assert_eq!(pairing.consume("AB39XK", true), Err(PairError::NotStarted));
}

#[test]
fn a_full_code_stays_open_while_the_host_has_no_space() {
    let pairing = Pairing::default();
    let full = pairing.start_full();
    for _ in 0..PAIRING_ATTEMPTS {
        assert_eq!(pairing.consume(&full, false), Err(PairError::NotReady));
    }
    assert_eq!(pairing.consume(&full, true), Ok(true));
    assert_eq!(pairing.consume(&full, true), Err(PairError::NotStarted));

    let desktop = pairing.start();
    assert_eq!(pairing.consume(&desktop, false), Ok(false));
}

#[test]
fn add_with_grant_persists_the_fixture_grant() {
    let store = store();
    let (info, token) = store.add_with_grant("qa-device", Grant::ALL);
    assert_eq!(info.grant, Grant::ALL);
    let caller = store.authenticate(&token).expect("paired");
    assert!(caller.grant.input && caller.grant.tabs && caller.grant.app);
    // Unassigned devices stay admitted nowhere (fail-closed scope).
    assert!(caller.space_ids.is_empty());
}

#[test]
fn fixture_spaces_are_born_on_the_device_and_persist() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let spaces: std::collections::BTreeSet<String> =
        ["qa-fixture-space".to_string()].into_iter().collect();
    let (_info, token) = store.add_with_grant_and_spaces("qa-device", Grant::ALL, spaces.clone());
    let caller = store.authenticate(&token).expect("paired");
    assert_eq!(caller.space_ids, spaces);
    let reloaded = DeviceStore::load(Some(path));
    assert_eq!(reloaded.authenticate(&token).expect("paired").space_ids, spaces);
}

#[test]
fn assign_checked_validates_epoch_is_idempotent_and_persists() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("remote-devices.json");
    let store = DeviceStore::load(Some(path.clone()));
    let (info, token) = store.add("phone");
    let initial = store.authenticate(&token).unwrap();
    assert_eq!(initial.grant_epoch, 1);
    assert!(initial.space_ids.is_empty());

    let spaces: std::collections::BTreeSet<String> =
        ["default".to_string(), "work".to_string()].into_iter().collect();
    let stale = store
        .assign_checked(&info.id, 0, spaces.clone())
        .expect_err("stale epoch must fail");
    assert!(stale.starts_with("stale_epoch:"));
    assert_eq!(store.authenticate(&token).unwrap().grant_epoch, 1);

    let assignment = store
        .assign_checked(&info.id, 1, spaces.clone())
        .expect("assign spaces");
    assert_eq!(assignment.id, info.id);
    assert_eq!(assignment.grant_epoch, 2);
    assert_eq!(assignment.space_ids, spaces);
    let revisions = store.subscribe();
    let again = store
        .assign_checked(&info.id, 2, spaces.clone())
        .expect("identical set is idempotent");
    assert_eq!(again.grant_epoch, 2);
    assert_eq!(again.space_ids, spaces);
    assert!(!revisions.has_changed().unwrap());

    let reloaded = DeviceStore::load(Some(path));
    let caller = reloaded.authenticate(&token).expect("persisted");
    assert_eq!(caller.grant_epoch, 2);
    assert_eq!(caller.space_ids, spaces);

    let cleared = reloaded
        .assign_checked(&info.id, 2, std::collections::BTreeSet::new())
        .expect("clear spaces");
    assert_eq!(cleared.grant_epoch, 3);
    assert!(cleared.space_ids.is_empty());

    assert!(reloaded
        .assign_checked("missing", 1, spaces.clone())
        .expect_err("unknown device")
        .starts_with("unknown_device:"));
    let blank: std::collections::BTreeSet<String> =
        [" ".to_string()].into_iter().collect();
    assert!(reloaded
        .assign_checked(&info.id, 3, blank)
        .expect_err("blank space")
        .starts_with("invalid_params:"));
    assert!(reloaded
        .assign_checked(&info.id, 3, ["".to_string()].into_iter().collect())
        .is_err());
}

#[test]
fn assign_checked_persist_failure_leaves_state_and_epoch_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let blocker = directory.path().join("blocker");
    fs::write(&blocker, b"not a directory").unwrap();
    let path = blocker.join("remote-devices.json");
    let store = DeviceStore::load(Some(path));
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    let revisions = store.subscribe();
    let spaces: std::collections::BTreeSet<String> =
        ["default".to_string()].into_iter().collect();
    let error = store
        .assign_checked(&info.id, before.grant_epoch, spaces.clone())
        .expect_err("write must fail");
    assert!(error.starts_with("persist_failed:"), "{error}");
    let after = store.authenticate(&token).unwrap();
    assert_eq!(after.grant_epoch, before.grant_epoch);
    assert!(after.space_ids.is_empty());
    assert!(!revisions.has_changed().unwrap());
}

#[test]
fn set_space_ids_admits_then_denies_and_bumps_epoch() {
    let store = store();
    let (info, token) = store.add("phone");
    let before = store.authenticate(&token).unwrap();
    assert!(before.space_ids.is_empty());
    assert!(!store.device_epoch_ok(&info.id, before.grant_epoch + 99));
    let spaces: std::collections::BTreeSet<String> =
        ["space-a".to_string()].into_iter().collect();
    assert!(store.set_space_ids(&info.id, spaces.clone()));
    // Same token now authenticates into the admitted scope; the old
    // epoch no longer matches, so scopes minted before assignment die.
    let after = store.authenticate(&token).unwrap();
    assert_eq!(after.space_ids, spaces);
    assert!(!store.device_epoch_ok(&info.id, before.grant_epoch));
    assert!(store.device_epoch_ok(&info.id, after.grant_epoch));
    // Clearing assignment returns the device to fail-closed denial.
    assert!(store.set_space_ids(&info.id, std::collections::BTreeSet::new()));
    assert!(store.authenticate(&token).unwrap().space_ids.is_empty());
    assert!(!store.set_space_ids("missing", spaces));
}

#[test]
fn a_pairing_race_does_not_resurrect_a_revoked_device_after_reload() {
    let directory = tempfile::tempdir().unwrap();
    let huge: std::collections::BTreeSet<String> = (0..4000)
        .map(|index| format!("space-{index:05}-{}", "x".repeat(48)))
        .collect();
    let delays = [
        Duration::from_micros(0),
        Duration::from_micros(20),
        Duration::from_micros(50),
        Duration::from_micros(100),
        Duration::from_micros(200),
        Duration::from_micros(500),
        Duration::from_millis(1),
        Duration::from_millis(2),
    ];
    for full in [false, true] {
        for delay in delays {
            let path = directory.path().join(format!(
                "remote-devices-{full}-{}.json",
                delay.as_nanos()
            ));
            let store = std::sync::Arc::new(DeviceStore::load(Some(path.clone())));
            let (victim, victim_token) =
                store.add_with_grant_and_spaces("victim", Grant::ALL, huge.clone());
            let pair_store = store.clone();
            let pair = std::thread::spawn(move || {
                if full {
                    pair_store.add_first_full(
                        "paired",
                        true,
                        std::collections::BTreeSet::new(),
                    )
                } else {
                    pair_store.add_with_grant_and_spaces(
                        "paired",
                        Grant::ALL,
                        std::collections::BTreeSet::new(),
                    )
                }
            });
            std::thread::sleep(delay);
            assert!(store.revoke(&victim.id));
            let _ = pair.join().unwrap();
            let reloaded = DeviceStore::load(Some(path));
            assert!(
                reloaded.authenticate(&victim_token).is_none(),
                "revoked device returned after reload (full={full}, delay={delay:?})"
            );
        }
    }
}
