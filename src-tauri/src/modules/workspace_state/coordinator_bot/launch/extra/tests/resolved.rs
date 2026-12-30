//! What the sandbox of each engine really becomes. The staged script runs with
//! its process starts and its network recorded instead of performed. A changed
//! mount, endpoint, argument, variable or settings file fails here.

use super::super::super::super::registry::entries;
use super::*;

const RESOLVED: &str = "resolved.json";

/// A stand-in for the installed CLI of `engine`, below `home`.
fn installed(engine: ChatEngine, home: &Path, unified: bool) -> Profile {
    let spec = engine.entry().unwrap().profile.unwrap();
    let binary = home.join("cli");
    fs::write(&binary, "fake").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut digest = format!("{:x}", Sha256::digest("fake"));
    let write = |path: &str, text: &str| {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    if let Some(m) = spec.mounts {
        if let Some(package) = m.package {
            let rows = r#"id:"a/text",inputModalities:["text"],id:"b/both",inputModalities:["text","image"]"#;
            write(&format!("{package}/dist/cli.mjs"), rows);
            if m.packed {
                digest = fingerprint(&binary, &home.join(package)).unwrap();
            }
        }
        if let Some(login) = m.login {
            write(login, "{}");
            if unified {
                write(&format!("{login}-unified"), "{}");
                write(&format!("{login}-unified-session"), "");
            }
        }
    }
    Profile {
        engine,
        spec,
        binary,
        profile: if spec.mounts.is_some() {
            home.to_owned()
        } else {
            home.join(format!(".{}", engine.id()))
        },
        version: spec.version,
        digest,
        helper_digest: String::new(),
    }
}

fn resolve(engine: ChatEngine, unified: bool) -> serde_json::Value {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let (script, stage) = installed(engine, &home, unified).stage("confined").unwrap();
    let output = Command::new("/usr/bin/python3")
        .args(["-I", "-c", include_str!("resolved.py")])
        .args([&script, &home, &stage.path().to_owned()])
        .stderr(Stdio::inherit())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", engine.id());
    serde_json::from_slice(&output.stdout).unwrap()
}

/// `TYLLER_UPDATE_SANDBOX=1` writes the file again: review its diff as the
/// change of the sandbox that it is. `TYLLER_SANDBOX_DUMP` names a folder that
/// gets every case in full.
#[test]
fn the_sandbox_of_each_engine_is_what_was_reviewed() {
    let dump = std::env::var_os("TYLLER_SANDBOX_DUMP").map(PathBuf::from);
    let mut lines = Vec::new();
    let engines = entries().filter(|e| e.profile.is_some()).map(|e| e.id);
    let runs: Vec<_> = engines
        .map(|id| {
            (
                id,
                std::thread::spawn(move || [false, true].map(|unified| resolve(id, unified))),
            )
        })
        .collect();
    for (id, run) in runs {
        let (id, all) = (id.id(), run.join().unwrap());
        let text = serde_json::to_string_pretty(&all).unwrap();
        if let Some(dir) = &dump {
            fs::write(dir.join(format!("{id}.json")), &text).unwrap();
        }
        let shown = all[1]["confined"].as_array().unwrap();
        let shown = shown.iter().find(|case| case["end"] == 0).unwrap();
        lines.push(format!(
            "{}: {}",
            serde_json::json!(id),
            serde_json::json!({ "cases": format!("{:x}", Sha256::digest(&text)), "example": shown })
        ));
    }
    let text = format!("{{\n{}\n}}\n", lines.join(",\n"));
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/modules/workspace_state/coordinator_bot/launch/extra/tests")
        .join(RESOLVED);
    if std::env::var_os("TYLLER_UPDATE_SANDBOX").is_some() {
        fs::write(&path, &text).unwrap();
    }
    assert!(
        fs::read_to_string(&path).unwrap() == text,
        "the sandbox of an engine changed"
    );
}
