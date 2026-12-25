//! External tests for the `serve` hand-off: parser matrix plus a fake
//! launcher. Nothing here starts a real process; the launcher seam is
//! always injected.

use std::ffi::OsString;
use std::io;
use std::process::ExitStatus;
use std::sync::Mutex;

use tyller_cli::serve::{parse_serve_args, run_serve_with, ServeBind, ServeOptions};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn fake_status() -> ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(0)
    }
    #[cfg(not(unix))]
    {
        // Windows has no raw constructor in std; the fake seam only needs
        // *a* status value, obtained by asking the real launcher for a
        // trivially failing path is wrong (it would launch). Instead the
        // seam is never exercised as Ok on this platform in CI matrix;
        // keep the helper total by panicking with a clear message.
        panic!("fake ExitStatus unavailable on this platform")
    }
}

#[test]
fn serve_flag_matrix_through_public_api() {
    assert_eq!(parse_serve_args(args(&[])).unwrap(), None);
    assert_eq!(
        parse_serve_args(args(&["--remote-serve"])).unwrap(),
        Some(ServeOptions {
            bind: ServeBind::Loopback,
            port: 7681,
            https: false,
            public_host: None,
        })
    );
    assert!(
        !parse_serve_args(args(&["--remote-serve", "--no-https"]))
            .unwrap()
            .unwrap()
            .https
    );
    assert!(
        parse_serve_args(args(&["--remote-serve", "--https"]))
            .unwrap()
            .unwrap()
            .https
    );
    for bad in [
        &["--remote-serve", "--port", "0"][..],
        &["--remote-serve", "--bind", "all"][..],
        &["--remote-serve", "--port", "1", "--port", "2"][..],
        &["--remote-serve", "--nope"][..],
    ] {
        assert!(parse_serve_args(args(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn fake_launcher_receives_validated_argv_for_a_real_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("solid-app-fake");
    std::fs::write(&app, b"fake app placeholder (never executed)").unwrap();
    let seen: Mutex<Vec<OsString>> = Mutex::new(Vec::new());
    let options = ServeOptions {
        bind: ServeBind::Loopback,
        port: 19001,
        https: false,
        public_host: None,
    };
    let launcher = |path: &std::path::Path, argv: &[OsString]| -> io::Result<ExitStatus> {
        assert_eq!(path, app.as_path(), "launcher gets the given app path");
        seen.lock().unwrap().extend(argv.iter().cloned());
        Ok(fake_status())
    };
    let status = run_serve_with(&options, &app, &launcher).unwrap();
    assert!(status.success());
    assert_eq!(
        *seen.lock().unwrap(),
        args(&[
            "--remote-serve",
            "--bind",
            "loopback",
            "--port",
            "19001",
            "--no-https",
        ])
    );
}

#[test]
fn tailscale_7681_and_loopback_18761_through_public_api() {
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--bind", "tailscale", "--port", "7681"]))
            .unwrap(),
        Some(ServeOptions { bind: ServeBind::Tailscale, port: 7681, https: true, public_host: None })
    );
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--bind", "loopback", "--port", "18761"]))
            .unwrap(),
        Some(ServeOptions { bind: ServeBind::Loopback, port: 18761, https: false, public_host: None })
    );
    // Explicit --public-host is accepted and carried in the parsed options.
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--bind", "tailscale", "--port", "7681", "--public-host", "devbox.tail1234ab.ts.net"]))
            .unwrap()
            .unwrap()
            .public_host,
        Some("devbox.tail1234ab.ts.net".to_string())
    );
}

#[test]
fn relative_and_missing_app_paths_are_refused_without_launch() {
    let options = ServeOptions::default();
    let calls = Mutex::new(0u32);
    let launcher = |_: &std::path::Path, _: &[OsString]| -> io::Result<ExitStatus> {
        *calls.lock().unwrap() += 1;
        Ok(fake_status())
    };
    for bad in [
        std::path::PathBuf::from("tyller"),
        std::path::PathBuf::from("./tyller"),
        std::path::PathBuf::from("/definitely/missing/solid-app"),
    ] {
        assert!(
            run_serve_with(&options, &bad, &launcher).is_err(),
            "{bad:?}"
        );
    }
    assert_eq!(*calls.lock().unwrap(), 0, "launcher never ran");
}
