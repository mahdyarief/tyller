use super::*;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tyller-usage-inventory-{}-{tag}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn home_local_bin_is_found_in_approved_bin() {
    let dir = temp_dir("home-local-bin");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("claude");
    write_script(&tool, "echo 2.1.3");
    let env = std::env::join_paths([bin.clone()]).unwrap();

    let dirs = trusted_paths(Some(env), Some(&home));
    assert!(dirs.contains(&canonical(&bin)));
    let found = find_tool("claude", &dirs, Some(&home)).expect("found in approved bin");
    assert_eq!(found, canonical(&tool));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn planted_program_in_project_folder_named_in_path_is_refused() {
    let dir = temp_dir("project-path");
    let home = dir.join("home");
    let project = dir.join("project");
    let planted = project.join("bin");
    let local_bin = home.join(".local").join("bin");
    fs::create_dir_all(&planted).unwrap();
    fs::create_dir_all(project.join("node_modules").join(".bin")).unwrap();
    fs::create_dir_all(&local_bin).unwrap();
    write_script(&planted.join("claude"), "echo 1.0.0");
    let env = std::env::join_paths([
        PathBuf::from("relative/bin"),
        PathBuf::from("."),
        project.clone(),
        project.join("node_modules").join(".bin"),
        planted.clone(),
        local_bin.clone(),
    ])
    .unwrap();

    let dirs = trusted_paths(Some(env), Some(&home));
    let canonical_project = canonical(&project);
    assert!(!dirs.iter().any(|d| !d.is_absolute()));
    assert!(!dirs.iter().any(|d| d.starts_with(&canonical_project)));
    assert!(dirs.contains(&canonical(&local_bin)));
    assert!(find_tool("claude", &[canonical(&planted)], Some(&home)).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn find_tool_resolves_trusted_executable_only() {
    let dir = temp_dir("find");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("claude");
    write_script(&tool, "echo 1.0.0");
    let dirs = vec![canonical(&bin)];
    let found = find_tool("claude", &dirs, Some(&home));
    assert_eq!(found.unwrap(), canonical(&tool));
    assert!(find_tool("codex", &dirs, Some(&home)).is_none());
    // Arbitrary directory outside approved install locations is rejected.
    let arbitrary = dir.join("bin");
    fs::create_dir_all(&arbitrary).unwrap();
    let bogus = arbitrary.join("claude");
    write_script(&bogus, "echo 1.0.0");
    assert!(find_tool("claude", &[canonical(&arbitrary)], Some(&home)).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn untrusted_symlink_is_ignored() {
    let dir = temp_dir("symlink");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    let outside = dir.join("outside");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let real = outside.join("codex");
    write_script(&real, "echo 1.0.0");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real, bin.join("codex")).unwrap();
        assert!(find_tool("codex", &[canonical(&bin)], Some(&home)).is_none());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn claude_and_npm_symlinks_inside_trusted_installations_resolve() {
    let dir = temp_dir("trusted-links");
    let home = dir.join("home");
    let local_bin = home.join(".local").join("bin");
    let versions = home
        .join(".local")
        .join("share")
        .join("claude")
        .join("versions");
    fs::create_dir_all(&local_bin).unwrap();
    fs::create_dir_all(&versions).unwrap();
    let binary = versions.join("2.1.3");
    write_script(&binary, "echo '2.1.3 (Claude Code)'");
    std::os::unix::fs::symlink(&binary, local_bin.join("claude")).unwrap();
    let dirs = vec![canonical(&local_bin)];
    let found = find_tool("claude", &dirs, Some(&home)).unwrap();
    assert_eq!(found, canonical(&binary));

    // npm global bin: <prefix>/bin/claude -> <prefix>/lib/node_modules/@anthropic-ai/claude-code/cli.js
    let prefix = home.join(".npm-global");
    let prefix_bin = prefix.join("bin");
    let pkg = prefix
        .join("lib")
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code");
    fs::create_dir_all(&prefix_bin).unwrap();
    fs::create_dir_all(&pkg).unwrap();
    let cli = pkg.join("cli.js");
    write_script(&cli, "echo 2.1.4");
    std::os::unix::fs::symlink(&cli, prefix_bin.join("claude")).unwrap();
    assert_eq!(
        find_tool("claude", &[canonical(&prefix_bin)], Some(&home)).unwrap(),
        canonical(&cli)
    );

    // project node_modules/.bin is never an approved install location.
    let npm_bin = dir.join("node_modules").join(".bin");
    let npm_pkg = dir.join("node_modules").join("claude-code");
    fs::create_dir_all(&npm_bin).unwrap();
    fs::create_dir_all(&npm_pkg).unwrap();
    let npm_cli = npm_pkg.join("cli.js");
    write_script(&npm_cli, "echo 2.1.5");
    std::os::unix::fs::symlink(&npm_cli, npm_bin.join("claude")).unwrap();
    assert!(find_tool("claude", &[canonical(&npm_bin)], Some(&home)).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn world_writable_approved_dir_is_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("world");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("claude");
    write_script(&tool, "echo 1.0.0");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o777)).unwrap();
    let dirs = trusted_paths(None, Some(&home));
    assert!(!dirs.contains(&canonical(&bin)));
    assert!(find_tool("claude", &[canonical(&bin)], Some(&home)).is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn version_parsing_numeric_only_and_bounded() {
    assert_eq!(
        parse_version("2.1.3 (Claude Code)\n"),
        Some("2.1.3".to_string())
    );
    assert_eq!(
        parse_version("\n  codex-cli 0.5.0  \nmore"),
        Some("0.5.0".to_string())
    );
    assert_eq!(parse_version("1.0.0-beta.1"), Some("1.0.0".to_string()));
    assert_eq!(parse_version("   \n"), None);
    assert_eq!(parse_version("no digits here"), None);
    assert_eq!(
        parse_version("1.0\u{0000}\u{0007}"),
        Some("1.0".to_string())
    );
    let long = format!("1.{}", "2".repeat(500));
    assert!(parse_version(&long).is_none());
}

#[test]
fn auth_parsers_only_recognize_known_shapes() {
    assert_eq!(
        parse_claude_auth("{\"loggedIn\":true,\"email\":\"a@b\"}"),
        "Authenticated"
    );
    assert_eq!(
        parse_claude_auth("{\"loggedIn\":false}"),
        "NotAuthenticated"
    );
    assert_eq!(parse_claude_auth("{\"email\":\"a@b\"}"), "Unknown");
    assert_eq!(parse_claude_auth("not json"), "Unknown");
    assert_eq!(
        parse_codex_auth("Logged in using ChatGPT\n"),
        "Authenticated"
    );
    assert_eq!(
        parse_codex_auth("Logged in using an API key - sk-secret\n"),
        "Authenticated"
    );
    assert_eq!(parse_codex_auth("Not logged in\n"), "NotAuthenticated");
    assert_eq!(parse_codex_auth("Logged out\n"), "Unknown");
    assert_eq!(parse_codex_auth(""), "Unknown");
}

#[cfg(unix)]
#[test]
fn probes_fake_cli_without_touching_real_accounts() {
    let dir = temp_dir("fake-cli");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    write_script(
        &claude,
        "if [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true}'; else echo '2.1.3 (Claude Code)'; fi",
    );
    let codex = bin.join("codex");
    write_script(
        &codex,
        "if [ \"$1\" = \"login\" ]; then echo 'Not logged in'; else echo 'codex-cli 0.5.0'; fi",
    );
    let agy = bin.join("agy");
    write_script(&agy, "echo 'agy 1.5.22'");
    let dirs = vec![canonical(&bin)];
    let claude_path = find_tool("claude", &dirs, Some(&home)).unwrap();
    assert_eq!(
        probe_version(&claude_path, &dirs),
        Some("2.1.3".to_string())
    );
    assert_eq!(
        probe_auth_status("claude", &claude_path, &dirs),
        "Authenticated"
    );
    let codex_path = find_tool("codex", &dirs, Some(&home)).unwrap();
    assert_eq!(probe_version(&codex_path, &dirs), Some("0.5.0".to_string()));
    assert_eq!(
        probe_auth_status("codex", &codex_path, &dirs),
        "NotAuthenticated"
    );
    let agy_path = find_tool("agy", &dirs, Some(&home)).unwrap();
    assert_eq!(probe_version(&agy_path, &dirs), Some("1.5.22".to_string()));
    assert_eq!(probe_auth_status("agy", &agy_path, &dirs), "Unknown");

    let noisy = bin.join("noisy");
    write_script(
        &noisy,
        "i=0; while [ $i -lt 2000 ]; do echo 'line of bogus output'; i=$((i+1)); done; echo '9.9.9'",
    );
    let noisy_dirs = vec![canonical(&bin)];
    // Output past the byte cap is truncated and yields no version.
    assert_eq!(probe_version(&noisy, &noisy_dirs), None);
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn codex_login_status_reads_stderr() {
    let dir = temp_dir("codex-stderr");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let codex = bin.join("codex");
    write_script(&codex, "echo 'Logged in using ChatGPT' >&2");
    let dirs = vec![canonical(&bin)];
    assert_eq!(probe_auth_status("codex", &codex, &dirs), "Authenticated");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn spawned_descendant_holding_stdout_does_not_hang() {
    let dir = temp_dir("descendant");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("claude");
    // Parent exits immediately while a background child keeps stdout open.
    write_script(&tool, "(/bin/sleep 30) & echo 1.0.0; exit 0");
    let dirs = vec![canonical(&bin)];
    let started = Instant::now();
    let _ = run_bounded(
        &tool,
        &dirs,
        &["--version"],
        Duration::from_millis(300),
        MAX_VERSION_BYTES,
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn slow_cli_times_out_with_unknown() {
    let dir = temp_dir("timeout");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    // PATH is cleared for probes, so exec an absolute binary.
    write_script(&claude, "exec /bin/sleep 30");
    let dirs = vec![canonical(&bin)];
    let started = Instant::now();
    let auth = probe_auth_status("claude", &claude, &dirs);
    assert_eq!(auth, "Unknown");
    assert!(started.elapsed() < AUTH_TIMEOUT + Duration::from_secs(2));
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn wait_idle(env: Option<OsString>, home: Option<PathBuf>, now: Instant) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let values = clients_at(env.clone(), home.clone(), false, now);
        if values
            .iter()
            .all(|value| value["inventoryPending"] != json!(true))
        {
            return values;
        }
        assert!(Instant::now() < deadline, "inventory did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn rows_appear_at_once_and_versions_fill_without_blocking_lock() {
    let dir = temp_dir("async-inventory");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_script(&bin.join("claude"), "sleep 0.6; echo '2.1.3 (Claude Code)'");
    write_script(&bin.join("codex"), "echo 'codex-cli 0.5.0'");
    write_script(&bin.join("agy"), "echo 'agy 1.5.22'");
    let env = std::env::join_paths([bin.clone()]).unwrap();
    let t0 = Instant::now();
    let started = Instant::now();
    let initial = clients_at(Some(env.clone()), Some(home.clone()), false, t0);
    assert!(started.elapsed() < Duration::from_millis(250));
    let claude = initial
        .iter()
        .find(|row| row["provider"] == json!("claude"))
        .unwrap();
    assert_eq!(claude["installed"], json!(true));
    assert_eq!(claude["version"], Value::Null);
    assert_eq!(claude["inventoryPending"], json!(true));

    let second_started = Instant::now();
    let again = clients_at(
        Some(env.clone()),
        Some(home.clone()),
        false,
        t0 + Duration::from_millis(10),
    );
    assert!(second_started.elapsed() < Duration::from_millis(150));
    let claude_again = again
        .iter()
        .find(|row| row["provider"] == json!("claude"))
        .unwrap();
    assert_eq!(claude_again["inventoryPending"], json!(true));

    let settled = wait_idle(Some(env), Some(home), t0);
    let version_of = |provider: &str| {
        settled
            .iter()
            .find(|row| row["provider"] == json!(provider))
            .unwrap()
            .clone()
    };
    assert_eq!(version_of("claude")["version"], json!("2.1.3"));
    assert_eq!(version_of("codex")["version"], json!("0.5.0"));
    assert_eq!(version_of("agy")["version"], json!("1.5.22"));
    assert_eq!(version_of("claude")["inventoryPending"], json!(false));
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cooldown_limits_explicit_refresh_and_auth_is_probed_once() {
    let dir = temp_dir("async-cooldown");
    let home = dir.join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = home.join("claude.log");
    write_script(
        &bin.join("claude"),
        &"echo \"$*\" >> \"LOGFILE\"\nif [ \"$1\" = \"auth\" ]; then echo '{\"loggedIn\":true}'; else echo '2.1.3 (Claude Code)'; fi"
            .replace("LOGFILE", &log.to_string_lossy()),
    );
    let env = std::env::join_paths([bin]).unwrap();
    let t0 = Instant::now();
    clients_at(Some(env.clone()), Some(home.clone()), false, t0);
    let settled = wait_idle(Some(env.clone()), Some(home.clone()), t0);
    let claude = settled
        .iter()
        .find(|row| row["provider"] == json!("claude"))
        .unwrap();
    assert_eq!(claude["version"], json!("2.1.3"));
    assert_eq!(claude["auth"], json!("Unknown"));
    let lines = || fs::read_to_string(&log).unwrap().lines().count();
    assert_eq!(lines(), 1);

    // First explicit refresh after a passive read checks auth once.
    let refreshed = clients_at(
        Some(env.clone()),
        Some(home.clone()),
        true,
        t0 + Duration::from_millis(50),
    );
    assert_eq!(
        refreshed
            .iter()
            .find(|row| row["provider"] == json!("claude"))
            .unwrap()["inventoryPending"],
        json!(true)
    );
    let settled = wait_idle(
        Some(env.clone()),
        Some(home.clone()),
        t0 + Duration::from_millis(50),
    );
    let claude = settled
        .iter()
        .find(|row| row["provider"] == json!("claude"))
        .unwrap();
    assert_eq!(claude["auth"], json!("Authenticated"));
    assert_eq!(lines(), 3);

    // Inside the cooldown an explicit refresh reuses the cache.
    clients_at(
        Some(env.clone()),
        Some(home.clone()),
        true,
        t0 + Duration::from_millis(100),
    );
    assert_eq!(lines(), 3);

    // After the cooldown it probes again.
    clients_at(
        Some(env.clone()),
        Some(home.clone()),
        true,
        t0 + REFRESH_COOLDOWN + Duration::from_secs(1),
    );
    let _ = wait_idle(
        Some(env),
        Some(home),
        t0 + REFRESH_COOLDOWN + Duration::from_secs(1),
    );
    assert_eq!(lines(), 5);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn client_shape_auth_unknown_by_default() {
    let c = client("claude", Some("1.0".to_string()), Some(true), None);
    assert_eq!(c["provider"], json!("claude"));
    assert_eq!(c["installed"], json!(true));
    assert_eq!(c["version"], json!("1.0"));
    assert_eq!(c["auth"], json!("Unknown"));
    assert_eq!(c["quotas"], json!([]));
    assert_eq!(c["inventoryPending"], json!(false));
    let missing = client("codex", None, Some(false), None);
    assert_eq!(missing["installed"], json!(false));
    assert_eq!(missing["version"], Value::Null);
    assert_eq!(fallback().len(), agents::all().count());
}
