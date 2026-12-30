use super::*;
use serde_json::json;

/// Closed tasks 1..=count, each with a run of its own.
fn closed(count: u32) -> TaskList {
    let mut list = TaskList::new();
    for i in 1..=u64::from(count) {
        let id = with_task(&mut list, &format!("T{i}"), 1000 + i).id;
        close(&mut list, id, 5000 + i);
    }
    list
}

fn close(list: &mut TaskList, id: u32, at: u64) {
    let task = list.tasks.iter_mut().find(|task| task.id == id).unwrap();
    task.runs = vec![format!("run-{id}")];
    let revision = task.revision;
    change(list, id, revision, Status::Done, at).unwrap();
}

fn change(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    status: Status,
    at: u64,
) -> Result<Update, TaskError> {
    let change = Change {
        status: Some(status),
        ..Change::default()
    };
    person_update(list, id, revision, change, at)
}

/// What the host does: the pages, then the list as it was, then the tasks go.
fn save(path: &Path, list: &mut TaskList) {
    let bytes = encode_list(list).unwrap();
    for page in plan_moves(path, list, |_| false) {
        std::fs::write(&page.page, &page.bytes).unwrap();
        moved(list, &page);
    }
    std::fs::write(path, bytes).unwrap();
}

fn all_older(path: &Path, list: &TaskList) -> Vec<Task> {
    let (mut found, mut before) = (Vec::new(), None);
    loop {
        let (tasks, next) = older(path, list, before).unwrap();
        found.extend(tasks);
        if next.is_none() {
            return found;
        }
        before = next;
    }
}

fn ids(tasks: &[Task]) -> Vec<u32> {
    let mut ids: Vec<u32> = tasks.iter().map(|task| task.id).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn closed_tasks_past_the_newest_move_and_keep_everything() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(330);
    let first = list.tasks[0].clone();
    save(&path, &mut list);
    assert_eq!(list.closed_count(), MAX_CLOSED);
    assert_eq!(ids(&list.tasks), (281..=330).collect::<Vec<_>>());
    assert_eq!(archived(&path, 1).unwrap(), Some(first), "nothing is cut");
    assert_eq!(ids(&all_older(&path, &list)), (1..=280).collect::<Vec<_>>());
    assert!(list.forgotten.contains(&"run-280".into()));

    // One read ends after the page with which it has enough.
    let (tasks, next) = older(&path, &list, None).unwrap();
    assert_eq!((tasks.len(), next), (81, Some(200)));
    assert_eq!(tasks[0].id, 280);

    let mut loaded = load(&path).unwrap();
    save(&path, &mut loaded);
    assert_eq!(create(&mut loaded, "Next", "", 9000).unwrap().id, 331);
}

#[test]
fn an_interrupted_move_loses_nothing_and_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(120);
    std::fs::write(&path, encode_list(&list).unwrap()).unwrap();
    // The first page is written, then the process ends.
    let page = plan_moves(&path, &list, |_| false).remove(0);
    std::fs::write(&page.page, &page.bytes).unwrap();
    list = load(&path).unwrap();
    assert_eq!(list.tasks.len(), 120, "the list still has them all");
    assert!(all_older(&path, &list).is_empty(), "none is shown twice");
    save(&path, &mut list);
    let mut seen = ids(&all_older(&path, &list));
    seen.extend(ids(&list.tasks));
    assert_eq!(seen, (1..=120).collect::<Vec<_>>());
}

#[test]
fn a_task_that_changed_while_its_page_was_written_stays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(52);
    let page = plan_moves(&path, &list, |_| false).remove(0);
    std::fs::write(&page.page, &page.bytes).unwrap();
    let revision = list.task(1).unwrap().revision;
    change(&mut list, 1, revision, Status::Planned, 9000).unwrap();
    moved(&mut list, &page);
    assert_eq!(list.task(1).unwrap().status, Status::Planned);
    assert!(list.task(2).is_none());
    assert_eq!(ids(&all_older(&path, &list)), [2], "the list counts");

    // Closed and moved again, it replaces its old copy.
    close(&mut list, 1, 1);
    save(&path, &mut list);
    let task = archived(&path, 1).unwrap().unwrap();
    assert_eq!((task.status, task.revision), (Status::Done, revision + 2));
}

#[test]
fn a_busy_task_and_the_tasks_of_a_damaged_page_stay_in_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(53);
    let pages = plan_moves(&path, &list, |task| task.id == 1);
    moved(&mut list.clone(), &pages[0]);
    std::fs::write(&pages[0].page, b"{cut").unwrap();
    assert!(plan_moves(&path, &list, |_| false).is_empty());
    assert_eq!(older(&path, &list, None), Err(Unreadable));
    assert_eq!(archived(&path, 2), Err(Unreadable));
    assert_eq!(std::fs::read(&pages[0].page).unwrap(), b"{cut");
    std::fs::write(&pages[0].page, &pages[0].bytes).unwrap();
    moved(&mut list, &pages[0]);
    assert!(list.task(1).is_some());
    assert_eq!(ids(&all_older(&path, &list)), [2, 3, 4]);
}

#[test]
fn a_list_started_anew_neither_reuses_ids_nor_overwrites_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(60);
    save(&path, &mut list);
    // A cut file still names its next id.
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    assert_eq!(load(&path).unwrap().next_id, 61);
    // Without it the archive says which ids were used.
    std::fs::write(&path, b"").unwrap();
    assert_eq!(load(&path).unwrap().next_id, 11);
    // An older version that knows no archive began at 1 again.
    let mut again = closed(51);
    again.tasks[0].created_at = 7;
    save(&path, &mut again);
    assert!(again.task(1).is_some(), "it waits in the list");
    assert_eq!(archived(&path, 1).unwrap().unwrap().created_at, 1001);
}

#[test]
fn a_file_above_the_limit_is_an_error_and_stays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).unwrap();
    assert_eq!(load(&path), Err(Unreadable));
    assert_eq!(peek(&path), Err(Unreadable));
    assert_eq!(
        std::fs::metadata(&path).unwrap().len() as usize,
        MAX_BYTES + 1
    );
}

#[test]
fn a_file_of_the_version_before_opens_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasklist-a.json");
    let mut list = closed(50);
    list.next_id = 400;
    for i in 0..60 {
        let id = with_task(&mut list, &format!("Open {i}"), 9000).id;
        list.tasks.last_mut().unwrap().parent_task = Some(id - 1);
    }
    list.forgotten = vec!["gone".into()];
    let bytes = serde_json::to_vec(&list).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(load(&path).unwrap(), list);
    assert!(!has_archive(&path));
    assert!(plan_moves(&path, &list, |_| false).is_empty());
    assert_eq!(encode_list(&list).unwrap(), bytes, "the same format");
}

#[test]
fn reopening_needs_room_among_the_open_tasks() {
    let mut list = closed(1);
    for i in 1..MAX_OPEN {
        with_task(&mut list, &format!("Open {i}"), 9000);
    }
    let revision = list.task(1).unwrap().revision;
    let mut full = list.clone();
    with_task(&mut full, "Open 200", 9000);
    let before = full.clone();
    let refused = change(&mut full, 1, revision, Status::Planned, 9001).unwrap_err();
    assert_eq!(refused.code, "queue_full");
    assert_eq!(full, before);
    change(&mut list, 1, revision, Status::Planned, 9001).unwrap();
    assert_eq!(list.open_count(), MAX_OPEN);
}

/// The longest texts the rules allow, in the characters that take most bytes.
fn worst(id: u32) -> Task {
    let text = |chars| "🍏".repeat(chars);
    let mut list = TaskList::new();
    create_with_criteria(
        &mut list,
        &text(MAX_TITLE),
        &text(MAX_NOTE),
        &text(MAX_NOTE),
        1,
    )
    .unwrap();
    let mut task = list.tasks.remove(0);
    let big = u64::MAX;
    task.id = id;
    task.status = Status::Done;
    task.runs = vec!["r".repeat(128); MAX_RUNS];
    task.reported_run = Some("r".repeat(128));
    task.parent_task = Some(u32::MAX);
    (task.revision, task.person_revision) = (big, big);
    (task.created_at, task.updated_at) = (big, big);
    (task.proposed, task.checked) = (true, true);
    task.decision = Some(Decision {
        questions: Vec::new(),
        revision: big,
        question: text(140),
        choices: vec![text(80); 4],
        recommended: Some(text(80)),
        confirm: true,
        answer: Some("\u{1}".repeat(2048)),
        closed: true,
        next: Some(u32::MAX),
    });
    let part = json!({"work":text(160),"worker":text(64),"files":text(160)});
    let args = json!({"kind":"feature",
        "plan":{"goal":text(240),"verify":text(240),"parts":vec![part; 6]},
        "summary":{"done":text(240),"parts":vec![text(160); 6],"files":vec![text(120); 20],
            "passed":u32::MAX,"total":u32::MAX,"unchecked":text(240)}});
    task.flow = flow::merge(&task, &args).unwrap();
    task
}

#[test]
fn the_longest_list_and_page_fit_their_files() {
    let row = serde_json::to_vec(&worst(1)).unwrap().len();
    assert!((40_000..50_000).contains(&row), "{row}");
    let mut list = TaskList::new();
    list.tasks = (0..(MAX_OPEN + 2 * MAX_CLOSED) as u32).map(worst).collect();
    list.forgotten = vec!["r".repeat(128); 100];
    let size = encode_list(&list).unwrap().len();
    assert!(size <= MAX_BYTES && 100 * row <= MAX_BYTES, "{size}");
}
