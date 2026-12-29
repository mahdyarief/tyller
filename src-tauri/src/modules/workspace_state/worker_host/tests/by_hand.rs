use super::*;

fn failed(rig: &AutoRig, start: &delegation::PendingStart, error: &str) -> String {
    let error = error.to_owned();
    match auto_start_with(
        &rig.workers,
        start,
        None,
        |_| Err(error),
        |_, _| panic!("nothing was reserved"),
    ) {
        AutoResult::Failed(reason) => reason,
        _ => panic!("expected failed"),
    }
}

fn started(rig: &AutoRig, name: &str) -> (u32, delegation::PendingStart) {
    let task = rig
        .workers
        .lock()
        .unwrap()
        .tasklists
        .create(&rig.space, "Check it", "", 1)
        .unwrap();
    let args =
        json!({"name":name,"provider":"pi","brief":"Check it","requestId":name,"task":task.id});
    let start = rig.admit(&args, false, false).unwrap();
    (task.id, start)
}

#[test]
fn a_failed_start_says_why_in_plain_words() {
    let rig = AutoRig::new(Approval::Always);
    for (name, error, reason) in [
        ("a", "CLI unavailable", "not installed"),
        ("b", "shared_required", "placement shared"),
        (
            "c",
            "/home/me/secret: no such file",
            "The worker could not start.",
        ),
    ] {
        let (task, start) = started(&rig, name);
        let told = failed(&rig, &start, error);
        assert!(told.contains(reason) && !told.contains("secret"), "{told}");
        let host = rig.workers.lock().unwrap();
        assert_eq!(host.tasklists.task(&rig.space, task).unwrap().note, told);
        assert_eq!(host.tasks.finished(&rig.space)[0].state, "failed");
    }
}

#[test]
fn a_refused_second_start_leaves_a_waiting_prompt_alone() {
    let rig = AutoRig::new(Approval::Always);
    let (task, start) = started(&rig, "second");
    {
        let mut host = rig.workers.lock().unwrap();
        let mut run = live(&rig.space);
        run.paste = Some("Prompt".into());
        host.live.insert("first".into(), run);
        host.tasklists
            .start_run(&rig.space, Some(task), "first", "Check it", false, 2)
            .unwrap();
    }
    let told = failed(&rig, &start, "worker_still_running");
    assert!(told.contains("still open"));
    let host = rig.workers.lock().unwrap();
    let listed = host.tasklists.task(&rig.space, task).unwrap();
    assert_eq!(listed.runs, ["first"]);
    assert!(host.tasks.finished(&rig.space).is_empty());
    let waits = host.waits_for_paste(&rig.space, task).unwrap();
    assert_eq!(
        (&waits["status"], &waits["prompt"]),
        (&json!("waiting_paste"), &json!("Prompt"))
    );
}
