use super::*;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempCase {
    dir: PathBuf,
}

impl TempCase {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tyller-export-legacy-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for TempCase {
    fn drop(&mut self) {
        // Cleans only this synthetic test temp dir; never touches user data.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn source_and_output(case: &TempCase) -> (PathBuf, PathBuf) {
    let source = case.path("legacy-copy");
    let output = case.path("private-export");
    fs::create_dir_all(&source).unwrap();
    (source, output)
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn collect_bytes(dir: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                stack.push(path);
            } else {
                bytes.extend(fs::read(&path).unwrap());
            }
        }
    }
    bytes
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn exports_valid_conversations_metadata_and_excludes_sensitive_settings() {
    let case = TempCase::new("valid");
    let (source, output) = source_and_output(&case);
    let store = json!({
        "sessions": [{"id": "s-one", "title": "One"}],
        "activeId": "s-one",
        "messages:s-one": [{"role": "user", "content": "hello from store"}],
        "messages:s-two": [{"role": "user", "content": "same conversation"}]
    });
    let store_bytes = serde_json::to_vec(&store).unwrap();
    write_file(&source.join("terax-ai-sessions.json"), &store_bytes);
    let versioned_bytes = br#"{
        "version": 2,
        "messages": [{"role": "user", "content": "same conversation"}]
    }"#
    .to_vec();
    write_file(
        &source.join("conversations/session-s-two.json"),
        &versioned_bytes,
    );
    let agents = br#"{"profiles":[{"id":"builtin:coder","name":"Coder"}]}"#;
    write_file(&source.join("terax-ai-agents.json"), agents);
    let snippets = br#"{"snippets":[{"id":"s1","handle":"echo","name":"Echo","description":"d","content":"echo hi"}]}"#;
    write_file(&source.join("terax-ai-snippets.json"), snippets);
    let todos = br#"{"todos:s-one":[{"id":"t1","title":"Todo","status":"pending"}]}"#;
    write_file(&source.join("terax-ai-todos.json"), todos);
    let settings = br#"{"apiKey":"SECRET-SETTING-VALUE"}"#;
    write_file(&source.join("terax-settings.json"), settings);
    write_file(&source.join("secrets.json"), br#"{"token":"SECRET-TOKEN"}"#);
    write_file(&source.join("notes.txt"), b"unrelated");

    let manifest = export_legacy(&source, &output).unwrap();

    assert_eq!(mode_of(&output), 0o700);
    assert_eq!(mode_of(&output.join("sessions")), 0o700);
    assert_eq!(mode_of(&output.join("manifest.json")), 0o600);
    assert_eq!(mode_of(&output.join("sessions/s-one.json")), 0o600);

    let exported_one: Value =
        serde_json::from_slice(&fs::read(output.join("sessions/s-one.json")).unwrap()).unwrap();
    assert_eq!(
        exported_one,
        json!([{"role":"user","content":"hello from store"}])
    );
    assert_eq!(
        fs::read(output.join("sessions/s-two.json")).unwrap(),
        versioned_bytes
    );
    assert!(!output.join("conflicts").exists());

    let metadata: Value =
        serde_json::from_slice(&fs::read(output.join("legacy/sessions.json")).unwrap()).unwrap();
    assert_eq!(metadata["sessions"][0]["title"], "One");
    assert_eq!(metadata["activeId"], "s-one");
    assert!(metadata.get("messages:s-one").is_none());
    assert!(metadata.get("messages:s-two").is_none());
    assert_eq!(
        fs::read(output.join("legacy/terax-ai-agents.json")).unwrap(),
        agents
    );
    assert_eq!(
        fs::read(output.join("legacy/terax-ai-snippets.json")).unwrap(),
        snippets
    );
    assert_eq!(
        fs::read(output.join("legacy/terax-ai-todos.json")).unwrap(),
        todos
    );

    let all_output = collect_bytes(&output);
    assert!(!contains(&all_output, b"SECRET-SETTING-VALUE"));
    assert!(!contains(&all_output, b"SECRET-TOKEN"));
    assert!(!output.join("legacy/terax-settings.json").exists());
    assert!(!output.join("damaged/terax-settings.json").exists());

    assert_eq!(
        fs::read(source.join("terax-settings.json")).unwrap(),
        settings
    );
    assert_eq!(
        fs::read(source.join("terax-ai-agents.json")).unwrap(),
        agents
    );
    assert_eq!(
        fs::read(source.join("terax-ai-sessions.json")).unwrap(),
        store_bytes
    );

    let skipped: Vec<&str> = manifest["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["source"].as_str())
        .collect();
    assert!(skipped.contains(&"terax-settings.json"));
    assert!(skipped.contains(&"secrets.json"));
    assert!(skipped.contains(&"notes.txt"));
    assert_eq!(manifest["conversations"].as_array().unwrap().len(), 2);
    let conv_two = manifest["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "s-two")
        .unwrap();
    assert_eq!(conv_two["deduplicatedLegacyStoreEntry"], true);
}

#[test]
fn preserves_conflicting_sources_separately_and_dedupes_equal_ones() {
    let case = TempCase::new("conflict");
    let (source, output) = source_and_output(&case);
    let store = json!({
        "sessions": [],
        "messages:c-one": [{"role": "user", "content": "from store"}],
        "messages:c-same": [{"role": "user", "content": "same"}]
    });
    write_file(
        &source.join("terax-ai-sessions.json"),
        &serde_json::to_vec(&store).unwrap(),
    );
    let conflict_bytes = br#"[{"role":"user","content":"from file"}]"#;
    write_file(
        &source.join("conversations/session-c-one.json"),
        conflict_bytes,
    );
    let same_bytes = br#"[
        {"role": "user", "content": "same"}
    ]"#;
    write_file(
        &source.join("conversations/session-c-same.json"),
        same_bytes,
    );

    let manifest = export_legacy(&source, &output).unwrap();

    assert!(!output.join("sessions/c-one.json").exists());
    assert_eq!(
        fs::read(output.join("conflicts/c-one/conversation-file.json")).unwrap(),
        conflict_bytes.to_vec()
    );
    let store_side: Value = serde_json::from_slice(
        &fs::read(output.join("conflicts/c-one/store-messages.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        store_side,
        json!([{"role": "user", "content": "from store"}])
    );
    assert_eq!(manifest["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["conflicts"][0]["id"], "c-one");
    assert!(manifest["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning
            .as_str()
            .unwrap()
            .contains("conflict for conversation c-one")));

    assert!(!output.join("conflicts/c-same").exists());
    assert_eq!(
        fs::read(output.join("sessions/c-same.json")).unwrap(),
        same_bytes.to_vec()
    );
    assert_eq!(manifest["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(
        manifest["conversations"][0]["deduplicatedLegacyStoreEntry"],
        true
    );
}

#[test]
fn preserves_damaged_and_future_files_verbatim() {
    let case = TempCase::new("damaged");
    let (source, output) = source_and_output(&case);
    let bad_store = b"{not json";
    write_file(&source.join("terax-ai-sessions.json"), bad_store);
    let bad_conv = br#"{"version":2,"messages":"nope"}"#;
    write_file(&source.join("conversations/session-bad.json"), bad_conv);
    let bad_agents = b"{broken";
    write_file(&source.join("terax-ai-agents.json"), bad_agents);
    let future_bytes = br#"{"version":3,"messages":[{"role":"user","content":"new schema"}]}"#;
    write_file(
        &source.join("conversations/session-future-one.json"),
        future_bytes,
    );

    let manifest = export_legacy(&source, &output).unwrap();

    assert_eq!(
        fs::read(output.join("damaged/terax-ai-sessions.json")).unwrap(),
        bad_store.to_vec()
    );
    assert_eq!(
        fs::read(output.join("damaged/conversations/session-bad.json")).unwrap(),
        bad_conv.to_vec()
    );
    assert_eq!(
        fs::read(output.join("damaged/terax-ai-agents.json")).unwrap(),
        bad_agents.to_vec()
    );
    assert_eq!(
        fs::read(output.join("future/conversations/session-future-one.json")).unwrap(),
        future_bytes.to_vec()
    );
    assert!(!output.join("sessions").exists());
    assert!(!output.join("legacy").exists());
    assert_eq!(manifest["damaged"].as_array().unwrap().len(), 3);
    assert_eq!(manifest["future"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["future"][0]["version"], 3);
}

#[test]
fn rejects_bad_ids_and_preserves_non_array_message_entries() {
    let case = TempCase::new("ids");
    let (source, output) = source_and_output(&case);
    let store = json!({
        "sessions": [],
        "messages:good": [{"role": "user", "content": "ok"}],
        "messages:bad": {"unexpected": true},
        "messages:../escape": [],
        "messages:has space": []
    });
    write_file(
        &source.join("terax-ai-sessions.json"),
        &serde_json::to_vec(&store).unwrap(),
    );
    write_file(&source.join("conversations/session-bad!.json"), b"[]");

    let manifest = export_legacy(&source, &output).unwrap();

    let good: Value =
        serde_json::from_slice(&fs::read(output.join("sessions/good.json")).unwrap()).unwrap();
    assert_eq!(good, json!([{"role": "user", "content": "ok"}]));
    let bad_entry: Value = serde_json::from_slice(
        &fs::read(output.join("damaged/legacy-store/messages-bad.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(bad_entry, json!({"unexpected": true}));
    assert!(!output.join("conversations/session-bad!.json").exists());
    assert!(!case.path("sessions").exists());
    assert_eq!(fs::read_dir(&case.dir).unwrap().count(), 2);

    let skipped: Vec<String> = manifest["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["source"].as_str().map(str::to_string))
        .collect();
    assert!(skipped
        .iter()
        .any(|source| source.contains("messages:../escape")));
    assert!(skipped
        .iter()
        .any(|source| source == "terax-ai-sessions.json#messages:has space"));
    assert!(skipped
        .iter()
        .any(|source| source == "conversations/session-bad!.json"));
    assert!(!skipped
        .iter()
        .any(|source| source == "terax-ai-sessions.json#messages:bad"));
    let recovered: Value =
        serde_json::from_slice(&fs::read(output.join("damaged/invalid-ids.json")).unwrap())
            .unwrap();
    assert_eq!(
        recovered,
        json!({"messages:has space":[], "messages:../escape":[]})
    );
}

#[test]
fn preserves_backups_and_quarantine_files() {
    let case = TempCase::new("backup");
    let (source, output) = source_and_output(&case);
    write_file(&source.join("conversations/session-a.json.bak"), b"old");
    write_file(
        &source.join("conversations/session-a.json.corrupt"),
        b"corrupt",
    );
    write_file(&source.join("conversations/session-a.json.v1.bak"), b"v1");
    let store_backup = b"{\"sessions\":[]}";
    write_file(
        &source.join("terax-ai-sessions.before-message-files.json"),
        store_backup,
    );

    let manifest = export_legacy(&source, &output).unwrap();

    assert_eq!(
        fs::read(output.join("backups/conversations/session-a.json.bak")).unwrap(),
        b"old".to_vec()
    );
    assert_eq!(
        fs::read(output.join("backups/conversations/session-a.json.corrupt")).unwrap(),
        b"corrupt".to_vec()
    );
    assert_eq!(
        fs::read(output.join("backups/conversations/session-a.json.v1.bak")).unwrap(),
        b"v1".to_vec()
    );
    assert_eq!(
        fs::read(output.join("backups/terax-ai-sessions.before-message-files.json")).unwrap(),
        store_backup.to_vec()
    );
    assert_eq!(manifest["backups"].as_array().unwrap().len(), 4);
    assert!(!output.join("sessions").exists());
    assert!(!output.join("damaged").exists());
}

#[test]
fn refuses_symlinks_in_source_and_source_root() {
    let case = TempCase::new("symlink");
    let (source, output) = source_and_output(&case);
    let outside = case.path("outside-secret.txt");
    write_file(&outside, b"outside-secret");
    fs::create_dir_all(source.join("conversations")).unwrap();
    std::os::unix::fs::symlink(&outside, source.join("conversations/session-link.json")).unwrap();
    std::os::unix::fs::symlink(&outside, source.join("terax-ai-sessions.json")).unwrap();
    let real_dir = case.path("real-source");
    fs::create_dir_all(&real_dir).unwrap();
    let linked_source = case.path("linked-source");
    std::os::unix::fs::symlink(&real_dir, &linked_source).unwrap();

    let manifest = export_legacy(&source, &output).unwrap();

    assert!(!output.join("sessions/link.json").exists());
    assert!(!output.join("legacy/sessions.json").exists());
    assert!(!contains(&collect_bytes(&output), b"outside-secret"));
    let skipped: Vec<&str> = manifest["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["source"].as_str())
        .collect();
    assert!(skipped.contains(&"conversations/session-link.json"));
    assert!(skipped.contains(&"terax-ai-sessions.json"));

    let second_output = case.path("private-export-two");
    let error = export_legacy(&linked_source, &second_output).unwrap_err();
    assert!(error.contains("symlink"));
    assert!(!second_output.exists());
}

#[test]
fn refuses_existing_output_and_output_inside_source() {
    let case = TempCase::new("output");
    let (source, output) = source_and_output(&case);
    write_file(&output, b"existing-file");
    let error = export_legacy(&source, &output).unwrap_err();
    assert!(error.contains("already exists"));
    assert_eq!(fs::read(&output).unwrap(), b"existing-file");

    let inside = source.join("export-out");
    let error = export_legacy(&source, &inside).unwrap_err();
    assert!(error.contains("outside"));
    assert!(!inside.exists());

    let valid_output = case.path("private-export-ok");
    export_legacy(&source, &valid_output).unwrap();
    assert_eq!(mode_of(&valid_output), 0o700);
}

#[test]
fn keeps_store_messages_when_conversation_file_is_future() {
    let case = TempCase::new("future-store");
    let (source, output) = source_and_output(&case);
    let store = json!({
        "sessions": [],
        "messages:f-one": [{"role": "user", "content": "from store"}]
    });
    write_file(
        &source.join("terax-ai-sessions.json"),
        &serde_json::to_vec(&store).unwrap(),
    );
    let future_bytes = br#"{"version":3,"messages":[{"role":"user","content":"future"}]}"#;
    write_file(
        &source.join("conversations/session-f-one.json"),
        future_bytes,
    );

    let manifest = export_legacy(&source, &output).unwrap();

    assert_eq!(
        fs::read(output.join("future/conversations/session-f-one.json")).unwrap(),
        future_bytes.to_vec()
    );
    let session: Value =
        serde_json::from_slice(&fs::read(output.join("sessions/f-one.json")).unwrap()).unwrap();
    assert_eq!(session, json!([{"role": "user", "content": "from store"}]));
    assert!(manifest["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning.as_str().unwrap().contains("future conversation")));
}

#[test]
fn cli_requires_exactly_two_paths() {
    assert!(run_cli(&[]).is_err());
    assert!(run_cli(&[OsString::from("one")]).is_err());
    assert!(run_cli(&[
        OsString::from("one"),
        OsString::from("two"),
        OsString::from("three")
    ])
    .is_err());
}
