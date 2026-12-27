fn main() {
    build_engine_guard();
    configure_sidecar();
    configure_test_manifest();
    tauri_build::build()
}

fn configure_test_manifest() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // The library's unit test harness needs general link args. Tauri embeds the app manifest separately.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
             processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
        println!("cargo:rustc-link-arg-cdylib=/MANIFEST:NO");
    }
}

fn configure_sidecar() {
    let Ok(target) = std::env::var("TARGET") else {
        return;
    };
    let extension = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    println!("cargo:rerun-if-changed=crates/tyller-cli/src");
    println!("cargo:rerun-if-changed=crates/tyller-cli/Cargo.toml");
    let path = std::path::PathBuf::from("binaries").join(format!("tyller-cli-{target}{extension}"));
    // A stale sidecar (built before the CLI gained e.g. `remote`) must
    // never pass: Tauri copies it over target/<profile>/tyller-cli, and
    // building `-p tyller` then overwrites the real CLI. Refresh from the
    // newest cargo artifact when the crate sources are newer.
    let src_newest = newest_cli_src_mtime();
    let sidecar_fresh = std::fs::metadata(&path).is_ok_and(|m| {
        m.is_file()
            && m.len() > 0
            && src_newest.is_none_or(|newest| m.modified().is_ok_and(|modified| modified >= newest))
    });
    if sidecar_fresh {
        return;
    }
    if let Some(artifact) = newest_cli_artifact(extension) {
        if std::fs::copy(&artifact, &path).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
            println!(
                "cargo:warning=refreshed stale tyller-cli sidecar from {}",
                artifact.display()
            );
            return;
        }
    }
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!(
            "release sidecar {} is missing or empty; run pnpm build:cli before packaging",
            path.display()
        );
    }

    let mut config = std::env::var("TAURI_CONFIG")
        .map(|value| serde_json::from_str(&value).expect("parse TAURI_CONFIG"))
        .unwrap_or_else(|_| serde_json::json!({}));
    config["bundle"]["externalBin"] = serde_json::json!([]);
    std::env::set_var(
        "TAURI_CONFIG",
        serde_json::to_string(&config).expect("serialize TAURI_CONFIG"),
    );
}

/// Newest `tyller-cli` cargo artifact (bin output or build-script OUT_DIR
/// copy), so a `-p tyller` build stages the real CLI, not a stale sidecar.
/// Newest mtime across ALL `.rs` files under `crates/tyller-cli/src/`
/// (recursive) — not just `lib.rs`/`main.rs`.
fn newest_cli_src_mtime() -> Option<std::time::SystemTime> {
    fn walk(dir: &std::path::Path, newest: &mut Option<std::time::SystemTime>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, newest);
            } else if path.extension().is_some_and(|e| e == "rs") {
                if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                    if newest.is_none_or(|n| modified > n) {
                        *newest = Some(modified);
                    }
                }
            }
        }
    }
    let mut newest = None;
    walk(std::path::Path::new("crates/tyller-cli/src"), &mut newest);
    newest
}

fn newest_cli_artifact(extension: &str) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    // Match active Cargo PROFILE only: release->target/release, debug->target/debug. Never mix.
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    for profile in [profile.as_str()] {
        let base = std::path::PathBuf::from("target").join(profile);
        candidates.push(base.join(format!("tyller-cli{extension}")));
        if let Ok(build) = std::fs::read_dir(base.join("build")) {
            for entry in build.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("tyller-cli")
                {
                    candidates.push(
                        entry
                            .path()
                            .join("out")
                            .join(format!("tyller_cli{extension}")),
                    );
                }
            }
        }
    }
    candidates
        .into_iter()
        .filter(|p| p.is_file())
        .max_by_key(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        })
}

// Only the tested native Linux profile has a pinned provider pair.
fn build_engine_guard() {
    println!("cargo:rustc-check-cfg=cfg(engine_guard)");
    let target = std::env::var("TARGET").unwrap();
    if target != "x86_64-unknown-linux-gnu" || std::env::var("HOST").unwrap() != target {
        return;
    }
    let source = "src/modules/workspace_state/coordinator_bot/launch/guard.c";
    println!("cargo:rerun-if-changed={source}");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let status = std::process::Command::new("cc")
        .args(["-O2", "-Wall", "-Wextra", source, "-o"])
        .arg(out.join("engine-guard"))
        .status();
    if status.is_ok_and(|s| s.success()) {
        println!("cargo:rustc-cfg=engine_guard");
    } else {
        println!("cargo:warning=Engine sandbox helper unavailable, using CLI restrictions");
    }
}
