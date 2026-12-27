use super::*;
use std::{fs as disk, os::unix::fs::symlink};
pub(super) fn fixture() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_string();
    disk::write(dir.path().join("a"), "before").unwrap();
    let c = Context {
        workspace: dir.path().join("workspace"),
        space: SpaceKey {
            id: "bot".into(),
            root,
        },
        activation: 1,
        caller: Caller::Desktop("main".into()),
    };
    (dir, c)
}
pub(super) fn request(c: &Context) -> Request {
    Request {
        scope: Scope {
            workspace: c.workspace.clone(),
            space: c.space.clone(),
            activation: 1,
            generation: 4,
        },
        target: Target::new(&c.space.root, "a").unwrap(),
        action: Action::Read,
        task: Some(3),
    }
}
fn list(c: &Context, e: PolicyEdit) -> Vec<PolicyRow> {
    let ChatReply::Policy { rows, .. } = edit(c, 4, &e).unwrap() else {
        panic!()
    };
    rows
}

#[test]
fn default_empty_directory_grant_and_revoke() {
    let (_dir, c) = fixture();
    let r = request(&c);
    assert!(list(&c, PolicyEdit::List {}).is_empty());
    let rows = list(
        &c,
        PolicyEdit::Files {
            path: ".".into(),
            minutes: 5,
        },
    );
    assert!(rules().unwrap().iter().any(|e| e.allows(&r)));
    assert!(list(
        &c,
        PolicyEdit::Remove {
            id: rows[0].id.clone()
        }
    )
    .is_empty());
    assert!(edit(
        &c,
        4,
        &PolicyEdit::Files {
            path: ".".into(),
            minutes: 0
        }
    )
    .is_err());
    for name in ["policy", "approve", "recipe_add", "shell"] {
        assert!(grant::ReadTool::parse(name).is_err())
    }
}

#[test]
fn task_grant_exact_expiring_and_scoped() {
    let (_dir, c) = fixture();
    let r = request(&c);
    let e = Entry::new(r.clone(), State::Pending, 90).unwrap();
    let id = e.id.clone();
    rules().unwrap().push(e);
    let decide = PolicyEdit::Decide {
        id: id.clone(),
        choice: PolicyChoice::Task,
    };
    assert!(edit(&c, 5, &decide).is_err());
    list(&c, decide);
    let mut entries = rules().unwrap();
    let e = entries.iter_mut().find(|e| e.id == id).unwrap();
    assert!(e.allows(&r));
    for i in 0..5 {
        let mut other = r.clone();
        match i {
            0 => other.scope.generation += 1,
            1 => other.scope.activation += 1,
            2 => other.scope.space.id.push('x'),
            3 => other.task = Some(4),
            _ => other.action = Action::Write("new".into()),
        }
        assert!(!e.allows(&other));
    }
    e.expires = Instant::now();
    assert!(!e.allows(&r));
}

#[test]
fn remote_decision_needs_view_manage_assign_and_approve() {
    let decision = ChatAction::Policy {
        generation: 1,
        edit: PolicyEdit::Decide {
            id: "1".into(),
            choice: PolicyChoice::Once,
        },
    };
    for n in 0..16 {
        let g = OrchestrationGrant {
            view: n & 1 != 0,
            manage: n & 2 != 0,
            assign: n & 4 != 0,
            approve: n & 8 != 0,
            ..Default::default()
        };
        assert_eq!(permitted(&g, &decision), n == 15);
    }
}

#[test]
fn refuses_escape_hardlink_and_swap_after_review() {
    let (dir, c) = fixture();
    let t = request(&c).target;
    let a = dir.path().join("a");
    for path in ["../a", "/etc/passwd", "./a", "x/../a", ".env"] {
        assert!(Target::new(&c.space.root, path).is_err())
    }
    let b = dir.path().join("b");
    disk::hard_link(&a, &b).unwrap();
    assert!(t.apply(Some("bad")).is_err());
    disk::remove_file(&a).unwrap();
    symlink(&b, &a).unwrap();
    assert!(t.apply(Some("bad")).is_err());
    disk::remove_file(&a).unwrap();
    disk::write(&a, "replacement").unwrap();
    assert!(t.apply(Some("bad")).is_err());
    assert_eq!(disk::read_to_string(b).unwrap(), "before");
    assert_eq!(disk::read_to_string(a).unwrap(), "replacement");
}
#[test]
fn bounded_read_and_replace() {
    let (_dir, c) = fixture();
    let t = request(&c).target;
    t.apply(Some(&"€".repeat(9000))).unwrap();
    assert!(t.apply(None).unwrap().len() <= TOOL_BYTES);
    t.apply(Some("ok")).unwrap();
    assert_eq!(t.apply(None).unwrap(), "ok");
}
fn make(seconds: u32) -> Recipe {
    Recipe {
        name: "check".into(),
        program: "/usr/bin/make".into(),
        args: vec!["-s".into()],
        seconds,
    }
}
#[test]
fn fixed_arguments_no_shell() {
    let (_dir, c) = fixture();
    let mut r = request(&c);
    r.action = Action::Run(make(2));
    let e = Entry::new(r.clone(), State::Granted, 60).unwrap();
    let Action::Run(ref mut recipe) = r.action else {
        panic!()
    };
    recipe.args.push("different".into());
    assert!(!e.allows(&r));
    assert!(Recipe {
        program: "/bin/sh".into(),
        ..make(1)
    }
    .validate()
    .is_err());
}
#[test]
fn isolated_copy_filtered_read_only_and_bounded() {
    let (dir, c) = fixture();
    disk::write(dir.path().join(".env"), "synthetic").unwrap();
    disk::write(dir.path().join("secrets.json"), "synthetic").unwrap();
    disk::write(dir.path().join("Makefile"),"all:\n\t@test ! -e .env && test ! -e secrets.json && test -z \"$$HOME\" && ! touch file && head -c 16000 /dev/zero | tr '\\0' x\n").unwrap();
    let copy = recipe::snapshot(&Target::new(&c.space.root, ".").unwrap()).unwrap();
    assert!(!copy.path().join(".env").exists() && !copy.path().join("secrets.json").exists());
    assert!(copy.path().join("Makefile").is_file());
    if let Err(reason) = capability() {
        assert_disabled(reason);
        assert!(recipe::launch(&make(4), copy).is_err_and(|message| message == UNAVAILABLE));
        return;
    }
    let (ok, out) = recipe::launch(&make(4), copy)
        .unwrap()
        .finish(|| true)
        .unwrap();
    assert!(ok, "{}", out.chars().take(200).collect::<String>());
    assert_eq!(out.len(), TOOL_BYTES);
}

#[test]
fn ancestor_swap_and_protected_names_fail_closed() {
    let (dir, c) = fixture();
    let folder = dir.path().join("src");
    disk::create_dir(&folder).unwrap();
    disk::write(folder.join("a"), "x").unwrap();
    disk::write(folder.join(".env"), "synthetic").unwrap();
    assert!(Target::new(&c.space.root, "src/.env").is_err());
    let t = Target::new(&c.space.root, "src/a").unwrap();
    let moved = dir.path().join("other");
    disk::rename(&folder, &moved).unwrap();
    symlink(&moved, folder).unwrap();
    assert!(t.apply(None).is_err());
    assert!(Target::new(&c.space.root, "src/a").is_err());
}
