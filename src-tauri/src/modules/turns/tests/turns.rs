use super::*;
use crate::modules::git::review_page::{self, PageScope};
use crate::modules::git::testutil::TestRepo;
use tyller_control_protocol::hook::{AgentEvent, AgentName, HookFacts, HookKind};
use tyller_state::agents::reducer::{reduce_agent, ModelEvent};

fn happened(pty: u32, agent: &str, edge: Edge, at: u64) -> Happened {
    Happened {
        pty,
        agent: agent.into(),
        edge,
        at,
    }
}

fn agent(name: &str, pane: u32, provenance: Provenance, cwd: Option<&str>) -> Agent {
    let mut current = None;
    let mut facts = HookFacts::new(HookKind::Prompt);
    facts.cwd = cwd.map(str::to_owned);
    let hook = AgentEvent {
        pane_id: pane,
        pty_id: pane,
        agent: AgentName::Claude,
        facts,
        at: 0,
    };
    reduce_agent(&mut current, ModelEvent::Hook(&hook));
    let mut agent = current.unwrap();
    agent.agent = name.into();
    agent.provenance = provenance;
    agent
}

struct Folders {
    repo: TestRepo,
    turns: Turns,
}

impl Folders {
    fn new() -> Self {
        let repo = TestRepo::new();
        let opened = open_worktree(&repo.registry, &repo.path(), &repo.ws).unwrap();
        turn_marks::follow(&opened).unwrap();
        Self {
            repo,
            turns: Turns::default(),
        }
    }

    fn view(&self) -> FolderTurns {
        let opened = open_worktree(&self.repo.registry, &self.repo.path(), &self.repo.ws).unwrap();
        let root = display_path(&opened.local_path);
        self.turns.view(&root, &turn_marks::read(&opened).unwrap())
    }

    fn happen(&self, pty: u32, agent: &str, edge: Edge, at: u64) -> Vec<TurnView> {
        let what = vec![happened(pty, agent, edge, at)];
        self.turns
            .write_down(&self.repo.registry, &self.repo.path(), Some(pty), what);
        self.view().turns
    }
}

#[test]
fn a_turn_runs_then_ends_with_its_files() {
    let at = turn_marks::now_ms();
    let folder = Folders::new();
    let turns = folder.happen(7, "grok", Edge::Began, at);
    assert!(turns[0].running && !turns[0].open_ended);
    assert_eq!((turns[0].agent.as_str(), turns[0].pane), ("grok", Some(7)));
    folder.repo.write("a.txt", "1\n");
    let turns = folder.happen(7, "grok", Edge::Ended, at + 10);
    assert_eq!((turns[0].files, turns[0].running), (1, false));
    assert_eq!(turns[0].ended_at, Some(at + 10));
}

#[test]
fn a_turn_without_changes_is_forgotten() {
    let at = turn_marks::now_ms();
    let folder = Folders::new();
    folder.happen(1, "claude", Edge::Began, at);
    assert!(folder.happen(1, "claude", Edge::Ended, at + 10).is_empty());
}

#[test]
fn agents_that_share_a_folder_are_named_on_each_others_turns() {
    let at = turn_marks::now_ms();
    let folder = Folders::new();
    folder.happen(1, "claude", Edge::Began, at);
    folder.happen(2, "codex", Edge::Began, at + 5);
    folder.repo.write("a.txt", "1\n");
    folder.happen(1, "claude", Edge::Ended, at + 10);
    folder.repo.write("b.txt", "1\n");
    folder.happen(2, "codex", Edge::Ended, at + 20);
    folder.happen(1, "claude", Edge::Began, at + 30);
    folder.repo.write("c.txt", "1\n");
    let turns = folder.happen(1, "claude", Edge::Ended, at + 40);
    let others: Vec<&[String]> = turns.iter().map(|t| t.others.as_slice()).collect();
    assert_eq!(
        others,
        [&["codex".to_string()][..], &["claude".into()], &[]]
    );
}

#[test]
fn a_turn_cut_short_by_a_restart_is_open_ended() {
    let at = turn_marks::now_ms();
    let folder = Folders::new();
    folder.happen(1, "claude", Edge::Began, at);
    let restarted = Folders {
        repo: folder.repo,
        turns: Turns::default(),
    };
    let turns = restarted.happen(2, "codex", Edge::Began, at + 10);
    assert!(turns[0].open_ended && !turns[1].open_ended);
    // Nobody knows how long it ran, so it is not said to have shared anything.
    assert!(turns[1].others.is_empty());
}

#[test]
fn a_turn_ends_in_the_folder_it_began_in() {
    let mut inner = Inner::default();
    let one = agent("claude", 1, Provenance::Hook, Some("/one"));
    let began = inner.see(1, Some(&one));
    assert_eq!(began[0].0, Edge::Began);
    let ended = inner.see(1, None);
    assert_eq!(ended, [(Edge::Ended, began[0].1.clone())]);
    assert!(inner.agents.is_empty() && inner.places.is_empty());
}

#[test]
fn an_agent_without_hooks_has_no_turns() {
    let mut inner = Inner::default();
    for provenance in [Provenance::Process, Provenance::Osc] {
        assert!(inner
            .see(1, Some(&agent("freebuff", 1, provenance, None)))
            .is_empty());
    }
}

#[test]
fn nothing_is_kept_until_it_is_switched_on_and_nothing_after_it_is_off() {
    let at = turn_marks::now_ms();
    let repo = TestRepo::new();
    let refs = |repo: &TestRepo| repo.git(&["for-each-ref", "refs/tyller"]);
    let objects = |repo: &TestRepo| repo.git(&["count-objects"]);
    let before = objects(&repo);
    let folder = Folders {
        repo,
        turns: Turns::default(),
    };
    folder.repo.write("a.txt", "1\n");
    assert!(folder.happen(1, "claude", Edge::Began, at).is_empty());
    assert!(!folder.view().following && !folder.view().off);
    assert_eq!(
        (refs(&folder.repo), objects(&folder.repo)),
        (String::new(), before)
    );

    let opened =
        open_worktree(&folder.repo.registry, &folder.repo.path(), &folder.repo.ws).unwrap();
    turn_marks::follow(&opened).unwrap();
    // The turn that ran before is not half kept.
    assert!(folder.happen(1, "claude", Edge::Ended, at + 1).is_empty());
    assert_eq!(folder.happen(1, "claude", Edge::Began, at + 2).len(), 1);
    assert!(folder.view().following && !refs(&folder.repo).is_empty());

    turn_marks::unfollow(&opened).unwrap();
    turn_marks::forget(&opened).unwrap();
    assert_eq!(refs(&folder.repo), "");
    assert!(!folder.view().following && folder.view().off);
}

#[test]
fn the_switch_of_one_repository_leaves_turns_elsewhere_alone() {
    let at = turn_marks::now_ms();
    let kept = Folders::new();
    kept.happen(1, "claude", Edge::Began, at);
    let other = TestRepo::new();
    let opened = open_worktree(&other.registry, &other.path(), &other.ws).unwrap();
    turn_marks::follow(&opened).unwrap();
    let began = vec![happened(2, "codex", Edge::Began, at)];
    kept.turns
        .write_down(&other.registry, &other.path(), Some(2), began);
    turn_marks::unfollow(&opened).unwrap();
    kept.turns.switched(&display_path(&opened.local_path));
    let active: Vec<u32> = kept.turns.lock().active.keys().copied().collect();
    assert_eq!(active, [1]);
    assert!(kept.view().turns[0].running);
}

#[test]
fn a_linked_worktree_follows_with_its_repository() {
    let folder = Folders::new();
    let (_dir, scratch) = crate::modules::git::testutil::scratch();
    let side = scratch.join("side");
    let path = side.to_str().unwrap();
    folder
        .repo
        .git(&["worktree", "add", "-q", path, "-b", "side"]);
    std::fs::create_dir(side.join("deep")).unwrap();
    assert!(turn_marks::followed(&side.join("deep")));
    assert!(!turn_marks::followed(&scratch));
}

#[test]
fn who_works_here_is_known_with_and_without_turns() {
    let folder = Folders::new();
    let (registry, root) = (&folder.repo.registry, folder.repo.path());
    folder.repo.write("deep/a.txt", "1\n");
    let deep = format!("{root}/deep");
    let above = Path::new(&root)
        .parent()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    {
        let mut inner = folder.turns.lock();
        inner.see(1, Some(&agent("claude", 1, Provenance::Hook, Some(&deep))));
        inner.see(2, Some(&agent("freebuff", 2, Provenance::Process, None)));
        inner.see(
            3,
            Some(&agent("codex", 3, Provenance::Hook, Some("/elsewhere"))),
        );
        inner.see(4, Some(&agent("gemini", 4, Provenance::Hook, Some(&above))));
        // On a server: the folder is not one of this computer.
        inner.see(5, Some(&agent("grok", 5, Provenance::Hook, Some(&root))));
    }
    let shown = display_path(&folder.repo.root);
    let here = folder.turns.here(registry, &shown, |place| {
        (place.pane != Some(5)).then(|| place.cwd.clone().unwrap_or(root.clone()))
    });
    assert_eq!(here.working, ["claude", "gemini"]);
    assert_eq!(here.unseen, ["freebuff"]);
}

#[test]
fn a_folder_is_one_folder_for_its_turns_and_its_review() {
    let folder = Folders::new();
    folder.happen(1, "claude", Edge::Began, turn_marks::now_ms());
    let (page, book) = review_page::page(
        &folder.repo.registry,
        &folder.repo.path(),
        &PageScope::Uncommitted,
        &WorkspaceEnv::Local,
    )
    .unwrap();
    assert!(folder.turns.view(&page.root, &book).turns[0].running);
}
