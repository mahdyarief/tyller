use super::*;
mod host;
use crate::modules::fs::to_canon;
use crate::modules::git::testutil::{git_in, scratch, TestRepo};
use std::fs;
use std::path::Path;

const PARTS: [Attempt; 2] = [
    Attempt {
        part: 2,
        run: "api-1",
    },
    Attempt {
        part: 3,
        run: "client-1",
    },
];

fn write(path: &Path, name: &str, value: &str) {
    fs::write(path.join(name), value).unwrap();
}

fn commit(path: &Path, name: &str, value: &str) {
    write(path, name, value);
    git_in(path, &["add", name]);
    git_in(path, &["commit", "-qm", name]);
}

fn compatible(path: &Path) -> bool {
    let api = fs::read_to_string(path.join("api")).unwrap();
    let client = fs::read_to_string(path.join("client")).unwrap();
    client.split(',').any(|version| version == api)
}

fn index(path: &Path) -> Vec<u8> {
    let index = git_in(path, &["rev-parse", "--git-path", "index"]);
    fs::read(path.join(index.trim())).unwrap()
}

struct Fixture {
    _home: tempfile::TempDir,
    repo: TestRepo,
    scope: Scope,
    api: Summary,
    client: Summary,
    integration: Summary,
}

impl Fixture {
    fn new() -> Self {
        let repo = TestRepo::new();
        let (_home, home) = scratch();
        repo.write("api", "1");
        repo.write("client", "1,2");
        let base = repo.commit_all("compatible base");
        let checkout = |task: u32, branch: &str| {
            let path = home.join(branch);
            repo.git(&["worktree", "add", "-b", branch, path.to_str().unwrap()]);
            repo.registry.authorize_derived(&path, &repo.root).unwrap();
            Summary {
                root: repo.space_root(),
                task: Some(task),
                path: to_canon(path),
                branch: Some(branch.into()),
                base: Some(base.clone()),
                integration_ref: Some("refs/heads/main".into()),
                dirty: false,
                approved_automatically: false,
                low_disk: false,
                exited: false,
                history: Vec::new(),
                pin: None,
                state: "bound".into(),
            }
        };
        let scope = Scope {
            space: "space".into(),
            root: repo.space_root(),
            task: 1,
            generation: 7,
        };
        let api = checkout(2, "api-work");
        let client = checkout(3, "client-work");
        let integration = checkout(1, "combined");
        commit(Path::new(&api.path), "api", "2");
        commit(Path::new(&client.path), "client", "1");
        Self {
            _home,
            repo,
            scope,
            api,
            client,
            integration,
        }
    }

    fn path(&self) -> &Path {
        Path::new(&self.integration.path)
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(self.path(), args)
    }

    fn evidence(&self) -> Evidence {
        let mut evidence = Evidence::default();
        for (attempt, checkout) in PARTS.into_iter().zip([&self.api, &self.client]) {
            evidence
                .record(&self.repo.registry, &self.scope, attempt, checkout)
                .unwrap();
        }
        evidence
    }

    fn merge(&self) {
        self.git(&["merge", "--no-edit", "api-work"]);
        self.git(&["merge", "--no-edit", "client-work"]);
    }

    fn candidate(&self) -> Candidate<'_> {
        Candidate {
            scope: &self.scope,
            required: &PARTS,
            checkout: &self.integration,
        }
    }

    fn check(&self, evidence: &mut Evidence, phase: Phase<'_>, outcome: Outcome) {
        let registry = &self.repo.registry;
        evidence.start(registry, self.candidate(), phase).unwrap();
        evidence
            .finish(registry, self.candidate(), phase, outcome)
            .unwrap();
    }

    fn done(&self, evidence: &Evidence) -> Result<Verdict, Retry> {
        evidence.done(
            &self.repo.registry,
            Delivery::Combined {
                candidate: self.candidate(),
                review: "review",
                test: "test",
            },
        )
    }

    fn passed(&self) -> Evidence {
        commit(Path::new(&self.client.path), "client", "2,1");
        let mut evidence = self.evidence();
        self.merge();
        assert!(compatible(self.path()));
        self.check(&mut evidence, Phase::Review("review"), Outcome::Passed);
        self.check(&mut evidence, Phase::Test("test"), Outcome::Passed);
        evidence
    }
}

#[test]
fn two_green_branches_fail_together_and_need_a_new_attempt_and_checks() {
    let f = Fixture::new();
    assert!(compatible(Path::new(&f.api.path)));
    assert!(compatible(Path::new(&f.client.path)));
    let mut evidence = f.evidence();
    let registry = &f.repo.registry;
    let review = Phase::Review("review");
    let test = Phase::Test("test");
    for branch in ["api-work", "client-work"] {
        assert_eq!(
            evidence.start(registry, f.candidate(), review),
            Err(Retry::Git(Problem::MissingCommit))
        );
        assert_eq!(f.done(&evidence), Err(Retry::Git(Problem::MissingCommit)));
        f.git(&["merge", "--no-edit", branch]);
    }
    assert!(!compatible(f.path()));
    f.check(&mut evidence, review, Outcome::Passed);
    evidence.start(registry, f.candidate(), test).unwrap();
    let outcome = if compatible(f.path()) {
        Outcome::Passed
    } else {
        Outcome::Failed
    };
    evidence
        .finish(registry, f.candidate(), test, outcome)
        .unwrap();
    assert_eq!(f.done(&evidence), Err(Retry::Test));
    assert_eq!(
        evidence.finish(registry, f.candidate(), test, Outcome::Passed),
        Err(Retry::Test)
    );

    let fixed = [
        PARTS[0],
        Attempt {
            part: 3,
            run: "client-2",
        },
    ];
    let candidate = Candidate {
        required: &fixed,
        ..f.candidate()
    };
    commit(Path::new(&f.client.path), "client", "2,1");
    evidence
        .record(registry, &f.scope, fixed[1], &f.client)
        .unwrap();
    assert_eq!(f.done(&evidence), Err(Retry::Parts));
    f.git(&["merge", "--no-edit", "client-work"]);
    assert!(compatible(f.path()));
    let done = |e: &Evidence| {
        e.done(
            registry,
            Delivery::Combined {
                candidate,
                review: "r2",
                test: "t2",
            },
        )
    };
    assert_eq!(done(&evidence), Err(Retry::Review));
    for phase in [Phase::Review("r2"), Phase::Test("t2")] {
        evidence.start(registry, candidate, phase).unwrap();
        evidence
            .finish(registry, candidate, phase, Outcome::Passed)
            .unwrap();
    }
    assert_eq!(done(&evidence), Ok(Verdict::SameCandidate));
}

#[test]
fn restart_rechecks_clean_tree_and_attempts_without_writing_any_index_or_user_files() {
    let f = Fixture::new();
    f.repo.write("README.md", "owner staged");
    f.repo.git(&["add", "README.md"]);
    f.repo.write("README.md", "owner unstaged");
    f.repo.write("private", "untracked");
    let snapshot = || {
        (
            f.repo.git(&["rev-parse", "HEAD"]),
            index(&f.repo.root),
            f.repo.staged("README.md"),
            f.repo.read("README.md"),
            f.repo.read("private"),
            index(Path::new(&f.api.path)),
            index(Path::new(&f.client.path)),
        )
    };
    commit(Path::new(&f.client.path), "client", "2,1");
    let before = snapshot();
    let mut evidence = f.evidence();
    f.merge();
    let initial_index = index(f.path());
    let head = f.git(&["rev-parse", "HEAD"]);
    f.check(&mut evidence, Phase::Review("review"), Outcome::Passed);
    f.check(&mut evidence, Phase::Test("test"), Outcome::Passed);
    let bytes = serde_json::to_vec(&evidence).unwrap();
    let restored: Evidence = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(f.done(&restored), Ok(Verdict::SameCandidate));
    assert_eq!(f.done(&restored), Ok(Verdict::SameCandidate));
    assert_eq!(f.done(&Evidence::default()), Err(Retry::Parts));
    assert_eq!(snapshot(), before);
    assert_eq!(index(f.path()), initial_index);
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert!(compatible(f.path()));
    assert!(f
        .git(&["--no-optional-locks", "status", "--porcelain"])
        .is_empty());

    write(f.path(), "other", "untracked");
    assert_eq!(f.done(&restored), Err(Retry::Git(Problem::Dirty)));
    fs::remove_file(f.path().join("other")).unwrap();
    write(f.path(), "api", "3");
    assert_eq!(f.done(&restored), Err(Retry::Git(Problem::Dirty)));
    f.git(&["add", "api"]);
    let staged = index(f.path());
    assert_eq!(f.done(&restored), Err(Retry::Git(Problem::Dirty)));
    assert_eq!(index(f.path()), staged);
    assert_eq!(f.git(&["show", ":api"]), "3");
    assert_eq!(fs::read_to_string(f.path().join("api")).unwrap(), "3");
    assert_eq!(snapshot(), before);
}

#[test]
fn same_tree_new_commit_during_or_after_checks_requires_fresh_evidence() {
    let f = Fixture::new();
    let mut evidence = f.passed();
    let registry = &f.repo.registry;
    let previous = evidence.clone();
    let test = Phase::Test("rerun");
    evidence.start(registry, f.candidate(), test).unwrap();
    let original = f.git(&["rev-parse", "HEAD^{tree}"]);
    f.git(&["commit", "--allow-empty", "-qm", "moved"]);
    assert_eq!(original, f.git(&["rev-parse", "HEAD^{tree}"]));
    assert_eq!(f.done(&previous), Err(Retry::Review));
    assert_eq!(
        evidence.finish(registry, f.candidate(), test, Outcome::Passed),
        Err(Retry::Test)
    );
    assert_eq!(f.done(&evidence), Err(Retry::Review));
    f.check(&mut evidence, Phase::Test("fresh-test"), Outcome::Unchecked);
    assert_eq!(f.done(&evidence), Err(Retry::Review));
}

#[test]
fn stale_or_missing_part_wrong_scope_and_revoked_checkout_cannot_pass() {
    let f = Fixture::new();
    let mut evidence = f.passed();
    let registry = &f.repo.registry;
    let before = evidence.clone();
    let old = [
        PARTS[0],
        Attempt {
            part: 3,
            run: "superseding",
        },
    ];
    for required in [&PARTS[..1], &old, &[PARTS[0], PARTS[0]]] {
        let candidate = Candidate {
            required,
            ..f.candidate()
        };
        assert_eq!(
            evidence.start(registry, candidate, Phase::Test("next")),
            Err(Retry::Parts)
        );
    }
    for scope in [
        Scope {
            generation: 8,
            ..f.scope.clone()
        },
        Scope {
            space: "other".into(),
            ..f.scope.clone()
        },
    ] {
        let candidate = Candidate {
            scope: &scope,
            ..f.candidate()
        };
        assert_eq!(
            evidence.start(registry, candidate, Phase::Test("next")),
            Err(Retry::Scope)
        );
    }
    assert!(registry.revoke_derived(f.path()));
    assert_eq!(f.done(&evidence), Err(Retry::Git(Problem::WrongCheckout)));
    assert_eq!(evidence, before);
}

#[test]
fn squash_and_merges_that_drop_a_part_are_not_evidence() {
    let f = Fixture::new();
    let evidence = f.evidence();
    f.git(&["merge", "--squash", "api-work"]);
    f.git(&["commit", "-qm", "squash"]);
    f.git(&["merge", "--no-edit", "client-work"]);
    assert_eq!(f.done(&evidence), Err(Retry::Git(Problem::MissingCommit)));
    f.git(&["merge", "--no-edit", "-s", "ours", "api-work"]);
    commit(f.path(), "api", "1");
    assert_eq!(
        f.done(&evidence),
        Err(Retry::Git(Problem::DifferentContent))
    );
}

#[test]
fn independent_outputs_and_non_code_have_explicit_reasons_even_outside_git() {
    let registry = WorkspaceRegistry::default();
    for reason in [Exemption::IndependentOutputs, Exemption::NonCode] {
        assert_eq!(
            Evidence::default().done(&registry, Delivery::Exempt(reason)),
            Ok(Verdict::NotApplicable(reason))
        );
    }
    let (_dir, root) = scratch();
    registry.authorize(&root).unwrap();
    let path = to_canon(&root);
    assert_eq!(
        git::candidate(&registry, &path, &path, None, None, std::iter::empty()),
        Err(Problem::NotGit)
    );
    assert!(!root.join(".git").exists());
    assert!(!Retry::Git(Problem::NotGit).recovery().is_empty());
}

#[test]
fn only_the_host_checkout_of_this_run_and_space_can_supply_the_part() {
    let f = Fixture::new();
    let mut host = super::super::Workers::default();
    let mut run = super::super::tests::live("space");
    run.talk.checkout = Some(f.api.clone());
    host.live.insert("api-1".into(), run);
    assert!(host.checkout_for_run("another", "api-1").is_none());
    assert!(host.checkout_for_run("space", "earlier").is_none());
    let checkout = host.checkout_for_run("space", "api-1").unwrap().clone();
    let registry = &f.repo.registry;
    let mut evidence = Evidence::default();
    let record =
        |e: &mut Evidence, checkout: &Summary| e.record(registry, &f.scope, PARTS[0], checkout);
    assert_eq!(record(&mut evidence, &f.client), Err(Retry::Scope));
    let mut wrong = checkout.clone();
    wrong.base = Some(f.git(&["rev-parse", "client-work"]).trim().into());
    assert_eq!(
        record(&mut evidence, &wrong),
        Err(Retry::Git(Problem::WrongBase))
    );
    wrong.base = Some(f.git(&["rev-parse", "api-work"]).trim().into());
    assert_eq!(
        record(&mut evidence, &wrong),
        Err(Retry::Git(Problem::NoChanges))
    );
    wrong.branch = Some("not-assigned".into());
    assert_eq!(
        record(&mut evidence, &wrong),
        Err(Retry::Git(Problem::WrongCheckout))
    );
    let api = Path::new(&checkout.path);
    write(api, "api", "3");
    assert_eq!(
        record(&mut evidence, &checkout),
        Err(Retry::Git(Problem::Dirty))
    );
    git_in(api, &["update-index", "--assume-unchanged", "api"]);
    assert_eq!(
        record(&mut evidence, &checkout),
        Err(Retry::Git(Problem::HiddenChanges))
    );
    assert_eq!(evidence, Evidence::default());
}

#[test]
fn a_different_checkout_at_the_same_commit_does_not_inherit_another_review() {
    let f = Fixture::new();
    let mut e = f.passed();
    let registry = &f.repo.registry;
    let phase = Phase::Review("again");
    e.start(registry, f.candidate(), phase).unwrap();
    let dir = f.path().with_file_name("other-checkout");
    f.git(&["worktree", "add", "-b", "another", dir.to_str().unwrap()]);
    registry.authorize_derived(&dir, &f.repo.root).unwrap();
    let other = Summary {
        path: to_canon(dir),
        branch: Some("another".into()),
        ..f.integration.clone()
    };
    let candidate = Candidate {
        checkout: &other,
        ..f.candidate()
    };
    assert_eq!(
        e.finish(registry, candidate, phase, Outcome::Passed),
        Err(Retry::Review)
    );
    assert_eq!(
        e.finish(
            registry,
            f.candidate(),
            Phase::Review("older"),
            Outcome::Passed
        ),
        Err(Retry::Review)
    );
    assert_eq!(
        e.finish(registry, f.candidate(), phase, Outcome::Passed),
        Err(Retry::Review)
    );
    f.check(&mut e, Phase::Review("fresh"), Outcome::Passed);
    f.check(&mut e, Phase::Test("retry"), Outcome::Unchecked);
    assert_eq!(
        e.done(
            registry,
            Delivery::Combined {
                candidate: f.candidate(),
                review: "fresh",
                test: "retry"
            }
        ),
        Err(Retry::Test)
    );
}
