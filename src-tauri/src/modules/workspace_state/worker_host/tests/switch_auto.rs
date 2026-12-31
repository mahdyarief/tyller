//! Explicit worker switch: request -> safe checkpoint -> official stop ->
//! confirmed exit -> exactly one replacement. The OS stop/spawn boundary is
//! faked as in the other auto-start tests; all host state is real.

use super::super::tasks::{SwitchIntent, SwitchPhase, Tasks};
use super::*;
use std::cell::Cell;
use std::path::PathBuf;

const NOW: u64 = 1_800_000_000_000;

/// The test `live()` constructor, under a name that is not shadowed by the
/// `live` HashMap field destructured in the drive blocks.
fn test_live(space: &str) -> Live {
    live(space)
}

fn rig() -> AutoRig {
    AutoRig::new(Approval::Always)
}

fn create_task(rig: &AutoRig) -> u32 {
    let mut host = rig.workers.lock().unwrap();
    host.tasklists
        .create(&rig.space, "REST API", "", 1)
        .unwrap()
        .id
}

/// A live worker bound to the task. `active` gives it fresh output, so it is
/// still working; otherwise its old timestamp makes it an idle checkpoint.
fn bound_old_worker(host: &mut Workers, space: &str, task: u32, active: bool) -> String {
    let id = "run-old".to_owned();
    let mut worker = live(space);
    worker.name = "studio-rest".into();
    worker.provider = "codex".into();
    worker.updated_at = if active { NOW } else { 0 };
    worker.talk.checkout = Some(
        serde_json::from_value(json!({
            "root": "/project",
            "task": task,
            "path": "/tree",
            "dirty": false,
            "state": "bound"
        }))
        .unwrap(),
    );
    host.live.insert(id.clone(), worker);
    host.tasklists
        .start_run(space, Some(task), &id, "studio-rest", false, NOW)
        .unwrap();
    id
}

fn switch_args(task: u32, request: &str) -> Value {
    json!({
        "task": task,
        "provider": "commandcode",
        "name": "rest-get",
        "brief": "Continue the REST API work, verify and report.",
        "requestId": request,
        "switch": true,
        "newWorker": true,
    })
}

fn find_file(dir: &std::path::Path, prefix: &str) -> PathBuf {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix))
        })
        .unwrap()
}

#[test]
fn an_explicit_switch_stops_the_idle_worker_and_starts_one_replacement() {
    let rig = rig();
    let task = create_task(&rig);
    {
        let mut host = rig.workers.lock().unwrap();
        bound_old_worker(&mut host, &rig.space, task, false);
    }
    let args = switch_args(task, "switch-1");
    {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let intent = tasks
            .switch_request(&rig.space, tasklists, live, &args, NOW)
            .unwrap();
        assert_eq!(intent.phase, SwitchPhase::Waiting);
        assert_eq!(intent.old_run.as_deref(), Some("run-old"));
    }

    let events = {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let mut stop = |_run: &str| Ok(());
        let mut spawn = |intent: &SwitchIntent| {
            // The handoff carries the original brief to the requested engine.
            assert_eq!(intent.provider, "commandcode");
            assert!(intent.brief.contains("REST API"), "{}", intent.brief);
            let id = "run-new-1".to_owned();
            let mut worker = test_live(&intent.space);
            worker.name = intent.name.clone().unwrap_or_else(|| "rest-get".into());
            worker.provider = intent.provider.clone();
            Ok((id, worker))
        };
        tasks.drive_switches(tasklists, live, &rig.space, NOW, &mut stop, &mut spawn)
    };

    let trace = format!("{events:?}");
    assert!(trace.contains("Stopped"), "{trace}");
    assert!(trace.contains("Spawned"), "{trace}");
    assert_eq!(events.len(), 2, "one stop and one spawn: {trace}");

    let mut host = rig.workers.lock().unwrap();
    assert!(!host.live.contains_key("run-old"), "old worker exited");
    let newest = host
        .tasklists
        .task(&rig.space, task)
        .unwrap()
        .runs
        .last()
        .cloned()
        .unwrap();
    assert_eq!(newest, "run-new-1");
    let replacement = host.live.get(&newest).expect("replacement is live");
    assert_eq!(replacement.provider, "commandcode");
    assert_eq!(replacement.name, "rest-get");
    let (intent_id, phase, new_run) = {
        let intent = &host.tasks.switches.by_space[&rig.space][0];
        (intent.id.clone(), intent.phase, intent.new_run.clone())
    };
    assert_eq!(phase, SwitchPhase::Done);
    assert_eq!(new_run.as_deref(), Some("run-new-1"));

    // A retried request is the same intent.
    let again_id = {
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        tasks
            .switch_request(&rig.space, tasklists, live, &args, NOW + 1)
            .unwrap()
            .id
    };
    assert_eq!(again_id, intent_id);

    // A later drive has nothing left to stop or spawn.
    let Workers {
        tasks,
        tasklists,
        live,
        ..
    } = &mut *host;
    let mut stop = |_: &str| -> Result<(), String> { panic!("no second stop") };
    let mut spawn =
        |_: &SwitchIntent| -> Result<(String, Live), String> { panic!("no second spawn") };
    let extra = tasks.drive_switches(tasklists, live, &rig.space, NOW + 2, &mut stop, &mut spawn);
    assert!(extra.is_empty(), "{extra:?}");
}

#[test]
fn a_busy_worker_waits_for_a_checkpoint_then_switches() {
    let rig = rig();
    let task = create_task(&rig);
    {
        let mut host = rig.workers.lock().unwrap();
        bound_old_worker(&mut host, &rig.space, task, true);
    }
    let args = switch_args(task, "switch-busy");
    {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        tasks
            .switch_request(&rig.space, tasklists, live, &args, NOW)
            .unwrap();
    }

    // Fresh output: the worker is still working, so the switch only waits.
    let events = {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let mut stop = |_: &str| -> Result<(), String> { panic!("must not stop busy worker") };
        let mut spawn = |_: &SwitchIntent| -> Result<(String, Live), String> {
            panic!("must not spawn before stop")
        };
        tasks.drive_switches(tasklists, live, &rig.space, NOW, &mut stop, &mut spawn)
    };
    let trace = format!("{events:?}");
    assert!(trace.contains("Waiting"), "{trace}");
    assert!(
        !trace.contains("Stopped") && !trace.contains("Spawned"),
        "{trace}"
    );
    {
        let host = rig.workers.lock().unwrap();
        assert!(host.live.contains_key("run-old"));
    }

    // It goes quiet past the idle threshold: the same drive now completes.
    let events = {
        let mut host = rig.workers.lock().unwrap();
        host.live.get_mut("run-old").unwrap().updated_at = 0;
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let mut stop = |_: &str| Ok(());
        let mut spawn = |intent: &SwitchIntent| {
            let mut worker = test_live(&intent.space);
            worker.provider = intent.provider.clone();
            Ok(("run-new-busy".to_owned(), worker))
        };
        tasks.drive_switches(tasklists, live, &rig.space, NOW, &mut stop, &mut spawn)
    };
    let trace = format!("{events:?}");
    assert!(
        trace.contains("Stopped") && trace.contains("Spawned"),
        "{trace}"
    );
    let host = rig.workers.lock().unwrap();
    assert!(!host.live.contains_key("run-old"));
    assert!(host.live.contains_key("run-new-busy"));
}

#[test]
fn stop_failures_retry_without_spawning_then_recover() {
    let rig = rig();
    let task = create_task(&rig);
    {
        let mut host = rig.workers.lock().unwrap();
        bound_old_worker(&mut host, &rig.space, task, false);
    }
    let args = switch_args(task, "switch-flaky");
    {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        tasks
            .switch_request(&rig.space, tasklists, live, &args, NOW)
            .unwrap();
    }

    let stop_calls = Cell::new(0u32);
    let fail_left = Cell::new(1u32);
    let spawn_calls = Cell::new(0u32);

    // First drive: the official stop fails once. Nothing is spawned and the
    // old worker stays, so a retry can stop it again.
    let events = {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let mut stop = |_: &str| {
            stop_calls.set(stop_calls.get() + 1);
            if fail_left.get() > 0 {
                fail_left.set(fail_left.get() - 1);
                Err("stop boom".to_owned())
            } else {
                Ok(())
            }
        };
        let mut spawn = |_: &SwitchIntent| -> Result<(String, Live), String> {
            spawn_calls.set(spawn_calls.get() + 1);
            Ok(("run-should-not-happen".to_owned(), test_live(&rig.space)))
        };
        tasks.drive_switches(tasklists, live, &rig.space, NOW, &mut stop, &mut spawn)
    };
    let trace = format!("{events:?}");
    assert!(trace.contains("StopFailed"), "{trace}");
    assert!(!trace.contains("Spawned"), "{trace}");
    assert_eq!(stop_calls.get(), 1, "one stop attempt per drive");
    assert_eq!(spawn_calls.get(), 0);
    {
        let host = rig.workers.lock().unwrap();
        assert!(
            host.live.contains_key("run-old"),
            "still running after failed stop"
        );
        let intent = &host.tasks.switches.by_space[&rig.space][0];
        assert_eq!(intent.phase, SwitchPhase::Waiting);
        assert_eq!(intent.stop_attempts, 1);
    }

    // Next drive: stop succeeds, exit is confirmed, replacement starts once.
    let events = {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        let mut stop = |_: &str| {
            stop_calls.set(stop_calls.get() + 1);
            if fail_left.get() > 0 {
                fail_left.set(fail_left.get() - 1);
                Err("stop boom".to_owned())
            } else {
                Ok(())
            }
        };
        let mut spawn = |intent: &SwitchIntent| {
            spawn_calls.set(spawn_calls.get() + 1);
            let mut worker = test_live(&intent.space);
            worker.provider = intent.provider.clone();
            Ok(("run-new-flaky".to_owned(), worker))
        };
        tasks.drive_switches(tasklists, live, &rig.space, NOW + 1, &mut stop, &mut spawn)
    };
    let trace = format!("{events:?}");
    assert!(
        trace.contains("Stopped") && trace.contains("Spawned"),
        "{trace}"
    );
    assert_eq!(stop_calls.get(), 2);
    assert_eq!(spawn_calls.get(), 1);
    let host = rig.workers.lock().unwrap();
    assert!(!host.live.contains_key("run-old"));
    assert!(host.live.contains_key("run-new-flaky"));
    assert_eq!(
        host.tasks.switches.by_space[&rig.space][0].phase,
        SwitchPhase::Done
    );
}

#[test]
fn a_switch_survives_restart_and_resumes_without_stopping_a_gone_worker() {
    let rig = rig();
    let task = create_task(&rig);
    {
        let mut host = rig.workers.lock().unwrap();
        bound_old_worker(&mut host, &rig.space, task, true);
    }
    let args = switch_args(task, "switch-restart");
    {
        let mut host = rig.workers.lock().unwrap();
        let Workers {
            tasks,
            tasklists,
            live,
            ..
        } = &mut *host;
        tasks
            .switch_request(&rig.space, tasklists, live, &args, NOW)
            .unwrap();
    }

    // The intent is durable: a fresh Tasks store loads the sidecar.
    let dir = rig._dir.path().to_path_buf();
    let sidecar = find_file(&dir, "switches-");
    let tasks_name =
        sidecar
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .replacen("switches-", "tasks-", 1);
    let tasks_path = sidecar.with_file_name(tasks_name);
    let mut fresh = Tasks::default();
    fresh.ensure(&rig.space, tasks_path);
    assert_eq!(
        fresh.switches.by_space[&rig.space][0].phase,
        SwitchPhase::Waiting
    );

    // Restart ended the old process: it is absent from live. Resume must not
    // try to stop it and must start the replacement exactly once.
    let events = {
        let mut host = rig.workers.lock().unwrap();
        host.live.remove("run-old");
        let Workers {
            tasklists, live, ..
        } = &mut *host;
        let mut stop = |_: &str| -> Result<(), String> { panic!("gone worker needs no stop") };
        let mut spawn = |intent: &SwitchIntent| {
            let mut worker = test_live(&intent.space);
            worker.provider = intent.provider.clone();
            Ok(("run-new-restart".to_owned(), worker))
        };
        fresh.drive_switches(tasklists, live, &rig.space, NOW + 5, &mut stop, &mut spawn)
    };
    let trace = format!("{events:?}");
    assert!(
        trace.contains("Spawned") && !trace.contains("Stopped"),
        "{trace}"
    );
    assert!(rig
        .workers
        .lock()
        .unwrap()
        .live
        .contains_key("run-new-restart"));
    assert_eq!(
        fresh.switches.by_space[&rig.space][0].phase,
        SwitchPhase::Done
    );
}
