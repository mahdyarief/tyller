use super::*;

#[test]
fn investigation_retry_while_another_part_is_running() {
    let mut r = Run::new(CoordinatorAccess::Full);
    r.h.tasklists.edit(S, |l| {
        let root = &mut l.tasks[0];
        root.flow = None;
        root.flow = flow::merge(root, &json!({"kind":"fix","testPolicy":"investigation"})).unwrap();
    });
    for part in [&mut r.f.api, &mut r.f.client] {
        part.base = Some(
            crate::modules::git::testutil::git_in(Path::new(&part.path), &["rev-parse", "HEAD"])
                .trim()
                .into(),
        );
    }
    r.begin(2, "audit", Phase::Execute).unwrap();
    r.begin(3, "other", Phase::Execute).unwrap();
    let receipt = r.report("audit", json!({})).unwrap();
    let seq = r.h.report_seq;
    assert_eq!(receipt["final"], true);
    for reload in [false, true] {
        if reload {
            let live = std::mem::take(&mut r.h.live);
            let path = r.f._home.path().join("reloaded.json");
            let bytes = list::encode_list(r.h.tasklists.list(S).unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            r.h = Workers::default();
            r.h.live = live;
            r.h.report_seq = seq;
            r.h.ensure_tasklist(S, path);
        }
        let before = r.h.tasklists.list(S).unwrap().clone();
        assert_eq!(r.report("audit", json!({})), Ok(receipt.clone()));
        assert!(r.report("audit", json!({"unchecked":"different"})).is_err());
        assert_eq!(r.h.report_seq, seq);
        assert_eq!(r.h.tasklists.list(S).unwrap(), &before);
        assert_eq!(r.row()["phase"], "execute");
    }
    let path = Path::new(&r.f.api.path);
    assert!(r.f.repo.registry.revoke_derived(path));
    assert!(r.report("audit", json!({})).is_err());
    r.f.repo
        .registry
        .authorize_derived(Path::new(&r.f.api.path), &r.f.repo.root)
        .unwrap();
    assert_eq!(r.report("audit", json!({})), Ok(receipt));
    assert_eq!(r.h.report_seq, seq);
    r.begin(2, "replacement", Phase::Execute).unwrap();
    assert!(r.report("audit", json!({})).is_err());
    r.report("replacement", json!({})).unwrap();
    r.close_part(2);
    r.report("other", json!({})).unwrap();
    r.close_part(3);
    assert!(r.row()["combined"].is_null());
    r.restart();
    assert_eq!(r.close(1, 2), Ok(Status::Done));
    assert_eq!(r.row()["testOutcome"], "failed");
}
