use super::*;
use task_list::{EntryKind, Status, TaskList};

fn path(c: &Context) -> PathBuf {
    task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap()
}
fn list(c: &Context) -> TaskList {
    task_list::load(&path(c)).unwrap()
}
fn task(c: &Context, status: Status) {
    let mut list = TaskList::new();
    task_list::create(&mut list, "Export", "", 1).unwrap();
    list.tasks[0].status = status;
    fs::write(path(c), task_list::encode_list(&list).unwrap()).unwrap();
}
fn say(key: &str, text: &str) -> ChatAction {
    ChatAction::CommentTask(TaskComment {
        task: 1,
        generation: 1,
        request: key.into(),
        text: text.into(),
        ..Default::default()
    })
}
fn turn(reply: ChatReply) -> String {
    match reply {
        ChatReply::Accepted { turn, .. } => turn,
        _ => panic!("not accepted"),
    }
}
fn talk(c: &Context) -> Vec<(EntryKind, String, Option<String>)> {
    let entries = list(c).tasks.remove(0).history.into_iter().skip(1);
    entries.map(|e| (e.kind, e.text, e.outcome)).collect()
}
fn open(c: &Context) -> Writer {
    Writer::open(c, journal::open(&c.workspace, &c.space).unwrap()).unwrap()
}
fn comments(w: &Writer) -> usize {
    let guide = "This is a comment on that task.";
    w.queue
        .iter()
        .filter(|j| j.input.matches(guide).count() == 1)
        .count()
}

#[test]
fn a_comment_is_one_turn_and_its_reply_goes_to_the_task() {
    let f = Fixture::new();
    let c = f.context(false);
    task(&c, Status::NeedsYou);
    turn(f.call(false, say("a", "finish")));
    f.idle();
    let talk = talk(&c);
    assert_eq!(talk.len(), 2, "{talk:?}");
    assert_eq!(
        (talk[0].0, talk[0].1.as_str(), talk[0].2.as_deref()),
        (EntryKind::Comment, "finish", Some("answered"))
    );
    assert_eq!(talk[1].0, EntryKind::Reply);
    let records = f.snapshot(false).page.records;
    let said = records.iter().find_map(|r| match &r.item {
        ChatItem::User { text, .. } => Some((r.request.clone().unwrap(), text.clone())),
        _ => None,
    });
    // The chat has the owner's words and not what only the agent reads.
    assert_eq!(
        said.unwrap(),
        (
            "comment/1/a".to_owned(),
            "Task #1 (\"Export\")\nComment: finish".to_owned()
        )
    );
    assert!(records.iter().any(|r| {
        matches!(&r.item, ChatItem::Assistant { text, partial: false, .. } if text.contains(&talk[1].1))
    }));
    // It decided nothing.
    let after = list(&c).tasks.remove(0);
    assert_eq!((after.status, after.revision), (Status::NeedsYou, 1));
    // A second try after the reply starts nothing again.
    turn(f.call(false, say("a", "finish")));
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 1);
    assert_eq!(self::talk(&c).len(), 2);
}

#[test]
fn a_comment_survives_a_restart_once_and_a_stopped_one_says_so() {
    let f = Fixture::new();
    let c = f.context(true);
    task(&c, Status::Waiting);
    let mut w = open(&c);
    let (first, _) = w.apply(&*f, f.context(true), say("a", "Use CSV")).unwrap();
    let (again, _) = w.apply(&*f, f.context(true), say("a", "Use CSV")).unwrap();
    let first = turn(first);
    assert_eq!((w.queue.len(), turn(again)), (1, first.clone()));
    w.apply(&*f, f.context(true), say("b", "And JSON")).unwrap();
    drop(w);
    let mut w = open(&c);
    w.restore_jobs(&*f).unwrap();
    w.resume_answers(&*f).unwrap();
    assert_eq!((w.queue.len(), comments(&w)), (2, 2));
    assert_eq!(talk(&c).len(), 2);
    let stop = ChatAction::Stop {
        turn: first,
        generation: 1,
    };
    w.apply(&*f, f.context(true), stop).unwrap();
    w.settle_comments(&*f);
    let talk = talk(&c);
    assert_eq!(talk[0].2.as_deref(), Some("stopped"));
    assert_eq!((talk[1].0, talk[1].2.clone()), (EntryKind::Comment, None));
}

#[test]
fn a_saved_comment_without_a_turn_is_sent_after_a_restart_and_an_unsaved_one_is_not() {
    let f = Fixture::new();
    let c = f.context(false);
    task(&c, Status::Planned);
    let mut w = open(&c);
    w.apply(&*f, f.context(false), say("a", "Use CSV")).unwrap();
    let kept = fs::read(wake::saved_path(&c)).unwrap();
    drop(w);
    // The host ended after the two files were written and before the chat had it.
    fs::remove_dir_all(wake::saved_path(&c).parent().unwrap()).unwrap();
    drop(open(&c));
    fs::write(wake::saved_path(&c), &kept).unwrap();
    let mut w = open(&c);
    w.resume_answers(&*f).unwrap();
    assert_eq!((w.queue.len(), comments(&w)), (1, 1));
    drop(w);
    fs::remove_dir_all(wake::saved_path(&c).parent().unwrap()).unwrap();
    drop(open(&c));
    fs::write(wake::saved_path(&c), kept).unwrap();
    task(&c, Status::Planned);
    let mut w = open(&c);
    w.resume_answers(&*f).unwrap();
    assert!(w.queue.is_empty());
}

#[test]
fn a_closed_task_and_an_unknown_image_are_refused_before_anything_is_saved() {
    let f = Fixture::new();
    let c = f.context(false);
    task(&c, Status::Done);
    let mut w = open(&c);
    let closed = w.apply(&*f, f.context(false), say("a", "Again"));
    assert_eq!(closed.err().unwrap(), "task_closed");
    task(&c, Status::Planned);
    let mut with = say("a", "Look");
    if let ChatAction::CommentTask(ask) = &mut with {
        ask.images = vec!["0".repeat(160)];
        ask.choice_revision = Some(w.selection.revision);
    }
    assert!(w.apply(&*f, f.context(false), with).is_err());
    assert!(w.queue.is_empty() && talk(&c).is_empty());
}
