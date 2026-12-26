//! Materialize the workspace's live IDs for every unrestricted device.
//! The stored list is a compatibility snapshot. Only explicit restrictions
//! make it authoritative. No workspace or PTY data is moved here.
use super::*;
use std::collections::BTreeSet;

impl DeviceStore {
    /// Called under the workspace session lock before waking remote polls.
    /// Pairing and admin changes take the devices lock before the catalog.
    pub(crate) fn sync_spaces<'a>(&self, ids: impl ExactSizeIterator<Item = &'a str> + Clone) {
        if self.catalog.lock().unwrap().as_ref().is_some_and(|known| {
            known.len() == ids.len() && ids.clone().all(|id| known.contains(id))
        }) {
            return;
        }
        let live: BTreeSet<_> = ids.map(str::to_owned).collect();
        let mut devices = self.devices.lock().unwrap();
        let mut changed = false;
        for device in devices.iter_mut() {
            if device.restricted_spaces || device.space_ids == live {
                continue;
            }
            // Workspace deletion is not an admin revocation. An in-flight
            // poll holding the previous IDs must see the new list.
            device
                .self_removed
                .extend(device.space_ids.difference(&live).cloned());
            device.self_removed.retain(|id| !live.contains(id));
            device.space_ids.clone_from(&live);
            changed = true;
        }
        *self.catalog.lock().unwrap() = Some(live);
        if changed {
            // This cache is rebuilt on every boot, including after a failed write.
            if let Err(error) = self.persist_candidate(&devices) {
                log::warn!("could not save current Space IDs: {error}");
            }
            drop(devices);
            self.revision.send_modify(|version| *version += 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn old_divergent_lists_follow_the_workspace_twice_without_changing_actions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        let (phone, a) = store.add_with_grant_and_spaces("phone", Grant::ALL, ids(&["a"]));
        let (_, b) = store.add_with_grant_and_spaces("pc", Grant::default(), ids(&["b"]));
        let mut file: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for row in file["devices"].as_array_mut().unwrap() {
            row.as_object_mut().unwrap().remove("restrictedSpaces");
        }
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        for _ in 0..2 {
            let store = DeviceStore::load(Some(path.clone()));
            store.sync_spaces(["a", "b"].into_iter());
            assert!(store.inventory().iter().all(|row| !row.restricted_spaces));
            for (token, grant) in [(&a, Grant::ALL), (&b, Grant::default())] {
                let caller = store.authenticate(token).unwrap();
                assert_eq!(caller.space_ids, ids(&["a", "b"]));
                assert_eq!(caller.grant, grant);
                assert_eq!(caller.grant_epoch, 1);
            }
            assert_eq!(store.authenticate(&a).unwrap().id, phone.id);
        }
    }

    #[test]
    fn live_membership_preserves_epochs_and_restrictions_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-devices.json");
        let store = DeviceStore::load(Some(path.clone()));
        store.sync_spaces(["a"].into_iter());
        let (owner, _) = store.add_first_full("owner", true, ids(&["a"]));
        let (other, token) = store.add_first_full("phone", false, ids(&["a"]));
        let mut wakes = store.subscribe();
        store.sync_spaces(["a", "b"].into_iter());
        assert!(wakes.has_changed().unwrap());
        wakes.borrow_and_update();
        assert_eq!(store.granted_spaces(&other.id, 1), Some(ids(&["a", "b"])));
        let assignment = store
            .browser_set_spaces(&owner.id, 1, &other.id, 1, ids(&["a", "b"]), false)
            .unwrap();
        assert_eq!(assignment.grant_epoch, 2);
        assert!(store.granted_spaces(&other.id, 1).is_none());
        let store = DeviceStore::load(Some(path));
        store.sync_spaces(["a", "b", "c"].into_iter());
        assert_eq!(
            store.authenticate(&token).unwrap().space_ids,
            ids(&["a", "b"])
        );
        assert_eq!(
            store.granted_spaces(&owner.id, 1),
            Some(ids(&["a", "b", "c"]))
        );
        store
            .update_checked(&other.id, Grant::ALL, &ids(&["a", "b", "c"]))
            .unwrap();
        store.sync_spaces(["a", "b", "c", "own"].into_iter());
        store.add_space(&other.id, "own", 3).unwrap();
        assert_eq!(
            store.granted_spaces(&other.id, 3),
            Some(ids(&["a", "b", "own"]))
        );
        assert!(store
            .browser_set_spaces(&other.id, 3, &owner.id, 1, ids(&[]), true)
            .is_err());
        store
            .browser_set_spaces(&owner.id, 1, &other.id, 3, ids(&[]), true)
            .unwrap();
        store.sync_spaces(["a", "b", "c", "own", "d"].into_iter());
        assert_eq!(
            store.granted_spaces(&other.id, 4),
            Some(ids(&["a", "b", "c", "own", "d"]))
        );
        store.revoke(&other.id);
        store.sync_spaces(["a"].into_iter());
        assert!(store.authenticate(&token).is_none());
    }
}
