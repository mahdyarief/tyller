//! The workspace core, the remote protocol, the PTY engine and the agent
//! build a small binary that runs on a server, with no UI and no async
//! runtime, so none of them may depend on the app, Tauri or Tokio's runtime.
//! They may depend on each other (the agent on the engine and the protocol,
//! all of them on the core).
//!
//! The engine does use `tokio::sync`: a bounded channel with async backpressure
//! for the writer queue, a oneshot per write and a watch for the replay
//! sequence. Those are channels, not a runtime (no reactor, no scheduler, no
//! I/O thread). `the_engine_names_tokio_only_for_channels` is what keeps it
//! that narrow, so allowing the agent on the engine cannot quietly link tokio's
//! runtime into it.

const FORBIDDEN: [&str; 3] = ["tauri", "tokio", "tyller"];

/// Dependency names from every `[...dependencies]` table of a manifest
/// (also target-specific ones and `[dependencies.name]` tables).
fn dependency_names(manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_dependencies = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_end_matches(']');
            if let Some((_, name)) = header.rsplit_once("dependencies.") {
                names.push(name.trim_matches('"').to_string());
                in_dependencies = false;
            } else {
                in_dependencies = header.ends_with("dependencies");
            }
            continue;
        }
        if in_dependencies {
            if let Some((name, _)) = line.split_once('=') {
                names.push(name.trim().trim_matches('"').to_string());
            }
        }
    }
    names
}

fn forbidden(name: &str) -> bool {
    FORBIDDEN.iter().any(|bad| {
        name == *bad || name.starts_with(&format!("{bad}-")) || name.starts_with(&format!("{bad}_"))
    }) && !ALLOWED.contains(&name)
}

/// The agent's own crates.
const ALLOWED: [&str; 3] = [
    "tyller-workspace-core",
    "tyller-remote-protocol",
    "tyller-pty-core",
];

fn check(crate_name: &str, manifest: &str, expected: &str) {
    let names = dependency_names(manifest);
    assert!(
        names.iter().any(|n| n == expected),
        "{crate_name}: the parse found {names:?}"
    );
    let bad: Vec<_> = names.iter().filter(|n| forbidden(n)).collect();
    assert!(
        bad.is_empty(),
        "forbidden {crate_name} dependencies: {bad:?}"
    );
}

#[test]
fn the_core_depends_on_neither_the_app_nor_tauri_nor_tokio() {
    check(
        "tyller-workspace-core",
        include_str!("../Cargo.toml"),
        "ignore",
    );
}

#[test]
fn the_protocol_and_the_agent_depend_on_neither_the_app_nor_tauri_nor_tokio() {
    check(
        "tyller-remote-protocol",
        include_str!("../../tyller-remote-protocol/Cargo.toml"),
        "tyller-workspace-core",
    );
    check(
        "tyller-agent",
        include_str!("../../tyller-agent/Cargo.toml"),
        "tyller-remote-protocol",
    );
}

#[test]
fn the_check_catches_each_kind_of_dependency() {
    let manifest = r#"
[package]
name = "x"

[dependencies]
serde = "1"
tauri = { version = "2" }

[target.'cfg(unix)'.dependencies]
tokio = "1"

[dependencies.tyller]
path = "../.."

[dev-dependencies]
tauri-plugin-fs = "2"
"#;
    let names = dependency_names(manifest);
    let bad: Vec<_> = names.iter().filter(|n| forbidden(n)).cloned().collect();
    assert_eq!(bad, ["tauri", "tokio", "tyller", "tauri-plugin-fs"]);
    assert!(!forbidden("serde") && !forbidden("tokenizers"));
    assert!(
        !forbidden("tyller-remote-protocol")
            && !forbidden("tyller-pty-core")
            && forbidden("tyller-control-protocol")
    );
}

/// Every `.rs` file under `dir`, so the source check cannot miss a module.
fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

/// The engine is a thread-based crate: it may name Tokio's channels and
/// nothing else. A runtime, a timer, a socket or a task there would follow the
/// engine into `tyller-agent`, which ships in the app's installers.
#[test]
fn the_engine_names_tokio_only_for_channels() {
    let manifest = include_str!("../../tyller-pty-core/Cargo.toml");
    let tokio = manifest
        .lines()
        .find(|line| line.trim_start().starts_with("tokio"))
        .expect("the engine's tokio dependency");
    assert!(
        tokio.contains("default-features = false"),
        "tokio must not bring its default features: {tokio}"
    );
    assert!(
        tokio.contains(r#"features = ["sync"]"#),
        "tokio is the engine's channels and nothing more: {tokio}"
    );

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tyller-pty-core/src");
    let mut files = Vec::new();
    rust_files(&dir, &mut files);
    assert!(!files.is_empty(), "{} holds no source", dir.display());

    let mut mentions = 0;
    for file in files {
        let source = std::fs::read_to_string(&file).unwrap();
        for (index, line) in source.lines().enumerate() {
            let Some(at) = line.find("tokio") else {
                continue;
            };
            mentions += 1;
            assert!(
                line[at..].starts_with("tokio::sync"),
                "{}:{}: the engine may name tokio only for its channels: {}",
                file.display(),
                index + 1,
                line.trim()
            );
        }
    }
    assert!(
        mentions > 0,
        "nothing in the engine names tokio: the check would pass vacuously"
    );
}
