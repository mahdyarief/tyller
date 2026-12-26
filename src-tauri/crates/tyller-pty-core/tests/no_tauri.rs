//! The engine is the part every later phase reuses outside the app (the host
//! process, the agent), so it may not reach for Tauri: not in its manifest and
//! not in its sources. `cargo tree -p tyller-pty-core | grep tauri` must stay
//! empty; this test is what CI runs instead of a shell pipe.

use std::path::Path;

#[test]
fn the_engine_names_no_tauri_type_or_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(
        !manifest.contains("tauri"),
        "tyller-pty-core must not depend on tauri:\n{manifest}"
    );

    let mut checked = 0;
    let mut paths = vec![root.join("src")];
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (number, line) in source.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let reaches_tauri = code.contains("tauri::")
                || code.contains("use tauri")
                || code.contains("extern crate tauri");
            assert!(
                !reaches_tauri,
                "{}:{} reaches into Tauri: {line}",
                path.display(),
                number + 1
            );
        }
        checked += 1;
    }
    assert!(checked > 10, "the engine's sources were not found");
}
