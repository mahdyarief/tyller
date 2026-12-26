use super::*;
use serde_json::json;
use std::fs;

const SESSION: &str = "12345678-1234-1234-1234-123456789abc";

fn temp_home(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tyller-usage-adapters-{}-{tag}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn claude_transcript_sample_is_parsed_and_key_stable() {
    let record = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05.000Z",
        "uuid": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "requestId": "req_123",
        "message": {
            "id": "msg_abc",
            "model": "  claude-sonnet-4-5\u{0007}\n  ",
            "usage": {
                "input_tokens": 120,
                "output_tokens": 45,
                "cache_read_input_tokens": 300,
                "cache_creation_input_tokens": 20
            }
        }
    });
    let at = timestamp_ms("2026-01-02T03:04:05.000Z").unwrap();
    let (sample, quotas) = parse("claude", SESSION, &record);
    assert!(quotas.is_empty());
    let sample = sample.expect("sample");
    assert_eq!(sample.at, at);
    assert_eq!(sample.model, "claude-sonnet-4-5");
    assert_eq!(
        (
            sample.input,
            sample.output,
            sample.cache_read,
            sample.cache_write
        ),
        (120, 45, 300, 20)
    );
    assert!(!sample.cumulative);
    assert_eq!(sample.cost_micros, None);
    assert!(!sample.key.is_empty());
    assert!(!sample.key.contains("msg_abc"));
    let (again, _) = parse("claude", SESSION, &record);
    assert_eq!(again.unwrap().key, sample.key);
    // Streaming rows with the same message id share a key.
    let mut streaming = record.clone();
    streaming["message"]["usage"]["output_tokens"] = json!(50);
    let (streamed, _) = parse("claude", SESSION, &streaming);
    assert_eq!(streamed.unwrap().key, sample.key);
}

#[test]
fn claude_transcript_rejects_mismatch_non_assistant_and_empty_usage() {
    let mut record = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05Z",
        "message": { "model": "claude-sonnet-4-5", "usage": { "input_tokens": 1 } }
    });
    assert!(
        parse("claude", "00000000-0000-0000-0000-000000000000", &record)
            .0
            .is_none()
    );
    record["sessionId"] = json!(SESSION);
    record["type"] = json!("user");
    assert!(parse("claude", SESSION, &record).0.is_none());
    record["type"] = json!("assistant");
    record["message"]["usage"] = json!({ "input_tokens": 0, "output_tokens": 0 });
    assert!(parse("claude", SESSION, &record).0.is_none());
    record["timestamp"] = json!("not-a-timestamp");
    assert!(parse("claude", SESSION, &record).0.is_none());
}

#[test]
fn codex_token_count_yields_cumulative_sample_and_quotas() {
    let record = json!({
        "timestamp": "2026-01-02T03:04:05.000Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": 1000,
                    "cached_input_tokens": 400,
                    "output_tokens": 50,
                    "reasoning_output_tokens": 10,
                    "total_tokens": 1050
                }
            },
            "rate_limits": {
                "primary": { "used_percent": 12.5, "window_minutes": 300, "resets_at": 1767323045 },
                "secondary": { "used_percent": 40, "window_minutes": 10080 }
            }
        }
    });
    let at = timestamp_ms("2026-01-02T03:04:05.000Z").unwrap();
    let (sample, quotas) = parse("codex", SESSION, &record);
    let sample = sample.expect("sample");
    assert_eq!(sample.at, at);
    assert_eq!(
        (
            sample.input,
            sample.output,
            sample.cache_read,
            sample.cache_write
        ),
        (600, 50, 400, 0)
    );
    assert!(sample.cumulative);
    assert_eq!(sample.model, "");
    assert_eq!(sample.cost_micros, None);
    assert_eq!(quotas.len(), 2);
    assert_eq!(quotas[0].window_minutes, 300);
    assert_eq!(quotas[0].used_percent, 12.5);
    assert_eq!(quotas[0].resets_at, Some(1_767_323_045_000));
    assert_eq!(quotas[0].at, at);
    assert_eq!(quotas[1].window_minutes, 10080);
    assert_eq!(quotas[1].resets_at, None);
    let (again, _) = parse("codex", SESSION, &record);
    assert_eq!(again.unwrap().key, sample.key);
}

#[test]
fn codex_session_meta_and_unknown_records_are_ignored() {
    let matching = json!({
        "type": "session_meta",
        "payload": { "id": SESSION, "model": "gpt-5" }
    });
    assert!(parse("codex", SESSION, &matching).0.is_none());
    assert!(parse("codex", SESSION, &matching).1.is_empty());
    let mismatch = json!({ "type": "session_meta", "payload": { "id": "other" } });
    assert!(parse("codex", SESSION, &mismatch).0.is_none());
    let other = json!({ "type": "event_msg", "payload": { "type": "task_complete" } });
    assert!(parse("codex", SESSION, &other).0.is_none());
    let explicit = json!({
        "timestamp": "2026-01-02T03:04:05Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "session_id": "00000000-0000-0000-0000-000000000000",
            "info": { "total_token_usage": { "input_tokens": 10, "output_tokens": 1 } }
        }
    });
    assert!(parse("codex", SESSION, &explicit).0.is_none());
    assert!(parse("codex", SESSION, &explicit).1.is_empty());
}

#[test]
fn codex_quota_sanitizes_bounds_and_skips_invalid_slots() {
    let record = json!({
        "timestamp": "2026-01-02T03:04:05Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": { "total_token_usage": { "input_tokens": 5, "cached_input_tokens": 9, "output_tokens": 0 } },
            "rate_limits": {
                "primary": { "used_percent": 140.0, "window_minutes": 300, "resets_at": "2026-01-03T00:00:00Z" },
                "secondary": { "used_percent": -3.0 }
            }
        }
    });
    let (sample, quotas) = parse("codex", SESSION, &record);
    let sample = sample.expect("sample");
    assert_eq!((sample.input, sample.cache_read), (0, 5));
    assert_eq!(quotas.len(), 1);
    assert_eq!(quotas[0].used_percent, 100.0);
    assert_eq!(quotas[0].resets_at, timestamp_ms("2026-01-03T00:00:00Z"));
}

#[test]
fn discover_rejects_untrusted_sessions() {
    let home = temp_home("untrusted");
    let root = home.join("work").join("proj");
    fs::create_dir_all(&root).unwrap();
    for session in [
        "../secret",
        "abc",
        "",
        "12345678-1234-1234-1234-123456789abc/..",
    ] {
        assert_eq!(discover("claude", &home, &root, session), None);
        assert_eq!(discover("codex", &home, &root, session), None);
    }
    fs::remove_dir_all(&home).ok();
}

#[test]
fn discover_claude_finds_exact_project_session() {
    let home = temp_home("claude");
    let root = home.join("work").join("proj");
    let encoded = claude_project_dir_name(&root);
    let project = home.join(".claude").join("projects").join(&encoded);
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{SESSION}.jsonl"));
    fs::write(&file, b"{}\n").unwrap();
    let found = discover("claude", &home, &root, SESSION).expect("found");
    assert_eq!(found, fs::canonicalize(&file).unwrap());
    fs::remove_dir_all(&home).ok();
}

#[test]
fn discover_codex_finds_dated_rollout() {
    let home = temp_home("codex");
    let root = home.join("work");
    let base = home.join(".codex").join("sessions");
    let dir = base.join("2026").join("01").join("02");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl"));
    fs::write(&file, b"{}\n").unwrap();
    let found = discover("codex", &home, &root, SESSION).expect("found");
    assert_eq!(found, fs::canonicalize(&file).unwrap());
    fs::remove_dir_all(&home).ok();
}

#[cfg(unix)]
#[test]
fn discover_rejects_symlinks_and_out_of_tree_paths() {
    use std::os::unix::fs::symlink;

    let home = temp_home("symlink");
    let outside = temp_home("outside");
    let root = home.join("work").join("proj");
    fs::create_dir_all(&root).unwrap();
    let outside_file = outside.join(format!("{SESSION}.jsonl"));
    fs::write(&outside_file, b"{}\n").unwrap();

    let encoded = claude_project_dir_name(&root);
    let project = home.join(".claude").join("projects").join(&encoded);
    fs::create_dir_all(&project).unwrap();
    symlink(&outside_file, project.join(format!("{SESSION}.jsonl"))).unwrap();
    assert_eq!(discover("claude", &home, &root, SESSION), None);

    let codex_dir = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("01")
        .join("02");
    fs::create_dir_all(&codex_dir).unwrap();
    symlink(
        &outside_file,
        codex_dir.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl")),
    )
    .unwrap();
    assert_eq!(discover("codex", &home, &root, SESSION), None);

    let link_dir = home.join(".codex").join("archived_sessions");
    symlink(&outside, &link_dir).unwrap();
    assert_eq!(discover("codex", &home, &root, SESSION), None);

    fs::remove_dir_all(&home).ok();
    fs::remove_dir_all(&outside).ok();
}

#[test]
fn claude_and_codex_explicit_cost_fields_are_validated() {
    let base = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05Z",
        "message": {
            "id": "msg_cost",
            "model": "claude-sonnet-4-5",
            "usage": {
                "input_tokens": 10,
                "output_tokens": 2,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 4
            }
        }
    });
    let mut record = base.clone();
    record["costUSD"] = json!(0.012345);
    assert_eq!(
        parse("claude", SESSION, &record).0.unwrap().cost_micros,
        Some(12345)
    );
    let mut record = base.clone();
    record["cost_usd"] = json!(0.5);
    assert_eq!(
        parse("claude", SESSION, &record).0.unwrap().cost_micros,
        Some(500_000)
    );
    let mut record = base.clone();
    record["cost_usd"] = json!(0);
    assert_eq!(
        parse("claude", SESSION, &record).0.unwrap().cost_micros,
        Some(0)
    );
    let mut record = base.clone();
    record["message"]["usage"]["costUSD"] = json!(0.001);
    assert_eq!(
        parse("claude", SESSION, &record).0.unwrap().cost_micros,
        Some(1000)
    );
    for bad in [
        json!("0.5"),
        json!(-0.5),
        json!(true),
        json!([1]),
        json!(1_000_001.0),
        json!(u64::MAX),
    ] {
        let mut record = base.clone();
        record["costUSD"] = bad.clone();
        assert_eq!(
            parse("claude", SESSION, &record).0.unwrap().cost_micros,
            None,
            "{bad}"
        );
    }
    let mut record = base.clone();
    record["message"]["content"] = json!([{ "type": "text", "text": "costUSD 9.99" }]);
    assert_eq!(
        parse("claude", SESSION, &record).0.unwrap().cost_micros,
        None
    );
    assert_eq!(usd_to_micros(f64::NAN), None);
    assert_eq!(usd_to_micros(f64::INFINITY), None);
    assert_eq!(usd_to_micros(f64::NEG_INFINITY), None);
    assert_eq!(usd_micros(&Value::from(f64::NAN)), None);
    assert_eq!(usd_micros(&json!(-0.000001)), None);
    assert_eq!(usd_micros(&json!(1_000_000.0)), Some(1_000_000_000_000));
    assert_eq!(usd_micros(&json!(1_000_000.1)), None);

    let codex = json!({
        "timestamp": "2026-01-02T03:04:05Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "cost_usd": 0.0025,
            "info": {
                "total_token_usage": {
                    "input_tokens": 10,
                    "cached_input_tokens": 4,
                    "output_tokens": 2
                }
            }
        }
    });
    let (sample, quotas) = parse("codex", SESSION, &codex);
    assert!(quotas.is_empty());
    let sample = sample.unwrap();
    assert_eq!(sample.cost_micros, Some(2500));
    assert_eq!((sample.input, sample.cache_read), (6, 4));
}

#[test]
fn cache_tokens_are_counted_and_invalid_counts_ignored() {
    let record = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05Z",
        "message": {
            "id": "msg_cache",
            "model": "claude-sonnet-4-5",
            "usage": {
                "input_tokens": 10,
                "output_tokens": 7,
                "cache_read_input_tokens": 500,
                "cache_creation_input_tokens": 60
            }
        }
    });
    let (sample, _) = parse("claude", SESSION, &record);
    let sample = sample.unwrap();
    assert_eq!(
        (
            sample.input,
            sample.output,
            sample.cache_read,
            sample.cache_write
        ),
        (10, 7, 500, 60)
    );

    let bad = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05Z",
        "message": {
            "id": "msg_bad",
            "model": "m",
            "usage": {
                "input_tokens": -5,
                "output_tokens": 7,
                "cache_read_input_tokens": 1e30,
                "cache_creation_input_tokens": "60"
            }
        }
    });
    let (sample, _) = parse("claude", SESSION, &bad);
    let sample = sample.unwrap();
    assert_eq!(
        (
            sample.input,
            sample.output,
            sample.cache_read,
            sample.cache_write
        ),
        (0, 7, 0, 0)
    );

    let empty = json!({
        "type": "assistant",
        "sessionId": SESSION,
        "timestamp": "2026-01-02T03:04:05Z",
        "message": {
            "id": "msg_empty",
            "model": "m",
            "usage": {
                "input_tokens": -5,
                "output_tokens": 0,
                "cache_read_input_tokens": 1e30
            }
        }
    });
    assert!(parse("claude", SESSION, &empty).0.is_none());
}

#[test]
fn session_ids_match_case_insensitively_without_cross_session() {
    let upper = SESSION.to_uppercase();
    let claude = json!({
        "type": "assistant",
        "sessionId": format!("  {} ", upper),
        "timestamp": "2026-01-02T03:04:05Z",
        "message": { "id": "msg_case", "model": "m", "usage": { "input_tokens": 3 } }
    });
    assert!(parse("claude", SESSION, &claude).0.is_some());
    let codex = json!({
        "timestamp": "2026-01-02T03:04:05Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "session_id": upper,
            "info": { "total_token_usage": { "input_tokens": 3 } }
        }
    });
    assert!(parse("codex", SESSION, &codex).0.is_some());
    let other = json!({
        "timestamp": "2026-01-02T03:04:05Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "session_id": "11111111-1111-1111-1111-111111111111",
            "info": { "total_token_usage": { "input_tokens": 3 } }
        }
    });
    assert!(parse("codex", SESSION, &other).0.is_none());
}

#[test]
fn discover_claude_maps_root_and_bounds_project_scan() {
    let home = temp_home("clauderoot");
    let root = home.join("work").join("proj");
    fs::create_dir_all(&root).unwrap();
    let projects = home.join(".claude").join("projects");

    let other_dir = projects.join("-unrelated-project");
    fs::create_dir_all(&other_dir).unwrap();
    fs::write(other_dir.join(format!("{SESSION}.jsonl")), b"{}\n").unwrap();
    assert_eq!(discover("claude", &home, &root, SESSION), None);

    let sub_root = root.join("sub");
    fs::create_dir_all(&sub_root).unwrap();
    let sub_dir = projects.join(claude_project_dir_name(&sub_root));
    fs::create_dir_all(&sub_dir).unwrap();
    let sub_file = sub_dir.join(format!("{SESSION}.jsonl"));
    fs::write(&sub_file, b"{}\n").unwrap();
    assert_eq!(
        discover("claude", &home, &root, SESSION),
        Some(fs::canonicalize(&sub_file).unwrap())
    );

    fs::remove_dir_all(&home).ok();
}

#[cfg(unix)]
#[test]
fn discover_claude_maps_symlinked_root_to_canonical_dir() {
    use std::os::unix::fs::symlink;

    // Canonical: the temporary folder of macOS is itself behind a symlink.
    let home = fs::canonicalize(temp_home("claudecanon")).unwrap();
    let real = home.join("real").join("proj");
    fs::create_dir_all(&real).unwrap();
    let link_root = home.join("link-proj");
    symlink(&real, &link_root).unwrap();
    let project = home
        .join(".claude")
        .join("projects")
        .join(claude_project_dir_name(&real));
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{SESSION}.jsonl"));
    fs::write(&file, b"{}\n").unwrap();
    let found = discover("claude", &home, &link_root, SESSION).expect("found");
    assert_eq!(found, fs::canonicalize(&file).unwrap());
    fs::remove_dir_all(&home).ok();
}

#[cfg(unix)]
#[test]
fn discover_rejects_symlinked_parent_boundaries() {
    use std::os::unix::fs::symlink;

    let outside = temp_home("parentoutside");
    let outside_projects = outside.join("projects");

    let home = temp_home("parentclaude");
    let root = home.join("work").join("proj");
    fs::create_dir_all(&root).unwrap();
    let encoded = claude_project_dir_name(&root);
    let outside_project = outside_projects.join(&encoded);
    fs::create_dir_all(&outside_project).unwrap();
    fs::write(outside_project.join(format!("{SESSION}.jsonl")), b"{}\n").unwrap();
    symlink(&outside, home.join(".claude")).unwrap();
    assert_eq!(discover("claude", &home, &root, SESSION), None);

    let home2 = temp_home("parentclaude2");
    let root2 = home2.join("work").join("proj");
    fs::create_dir_all(&root2).unwrap();
    let projects2 = home2.join(".claude").join("projects");
    fs::create_dir_all(&projects2).unwrap();
    symlink(
        &outside_project,
        projects2.join(claude_project_dir_name(&root2)),
    )
    .unwrap();
    assert_eq!(discover("claude", &home2, &root2, SESSION), None);

    let home3 = temp_home("parentcodex");
    let root3 = home3.join("work");
    fs::create_dir_all(&root3).unwrap();
    let outside_codex = outside.join("codex");
    let dated = outside_codex
        .join("sessions")
        .join("2026")
        .join("01")
        .join("02");
    fs::create_dir_all(&dated).unwrap();
    fs::write(
        dated.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl")),
        b"{}\n",
    )
    .unwrap();
    symlink(&outside_codex, home3.join(".codex")).unwrap();
    assert_eq!(discover("codex", &home3, &root3, SESSION), None);

    let home4 = temp_home("parentcodex2");
    let root4 = home4.join("work");
    fs::create_dir_all(&root4).unwrap();
    let sessions = home4.join(".codex").join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    symlink(
        outside_codex.join("sessions").join("2026"),
        sessions.join("2026"),
    )
    .unwrap();
    assert_eq!(discover("codex", &home4, &root4, SESSION), None);

    fs::remove_dir_all(&home).ok();
    fs::remove_dir_all(&home2).ok();
    fs::remove_dir_all(&home3).ok();
    fs::remove_dir_all(&home4).ok();
    fs::remove_dir_all(&outside).ok();
}

fn uuid_v7_session(ms: u64) -> String {
    format!("{:08x}-{:04x}-7000-8000-{:012x}", ms >> 16, ms & 0xffff, 0)
}

#[test]
fn discover_codex_prefers_uuid_v7_date_and_falls_back_to_archives() {
    let ms = timestamp_ms("2026-03-04T05:06:07Z").unwrap();
    let session = uuid_v7_session(ms);
    assert_eq!(uuid_v7_day(&session), Some((2026, 3, 4)));
    assert_eq!(uuid_v7_day(SESSION), None);

    let home = temp_home("codexv7");
    let root = home.join("work");
    fs::create_dir_all(&root).unwrap();
    let dir = home
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("03")
        .join("04");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-03-04T05-06-07-{session}.jsonl"));
    fs::write(&file, b"{}\n").unwrap();
    assert_eq!(
        discover("codex", &home, &root, &session),
        Some(fs::canonicalize(&file).unwrap())
    );

    let home2 = temp_home("codexv7fallback");
    let root2 = home2.join("work");
    fs::create_dir_all(&root2).unwrap();
    let wrong = home2
        .join(".codex")
        .join("sessions")
        .join("2026")
        .join("01")
        .join("02");
    fs::create_dir_all(&wrong).unwrap();
    let wrong_file = wrong.join(format!("rollout-2026-01-02T03-04-05-{session}.jsonl"));
    fs::write(&wrong_file, b"{}\n").unwrap();
    assert_eq!(
        discover("codex", &home2, &root2, &session),
        Some(fs::canonicalize(&wrong_file).unwrap())
    );

    let home3 = temp_home("codexarchive");
    let root3 = home3.join("work");
    fs::create_dir_all(&root3).unwrap();
    let archive = home3.join(".codex").join("archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    let archived = archive.join(format!("rollout-2026-01-02T03-04-05-{SESSION}.jsonl"));
    fs::write(&archived, b"{}\n").unwrap();
    assert_eq!(
        discover("codex", &home3, &root3, SESSION),
        Some(fs::canonicalize(&archived).unwrap())
    );

    fs::remove_dir_all(&home).ok();
    fs::remove_dir_all(&home2).ok();
    fs::remove_dir_all(&home3).ok();
}
