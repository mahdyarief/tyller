use super::*;

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn absent_marker_returns_none() {
    assert_eq!(parse_serve_args(args(&[])).unwrap(), None);
    assert_eq!(
        parse_serve_args(args(&["--port", "9000"])).unwrap(),
        None,
        "options without the marker are not a serve launch"
    );
}

#[test]
fn subcommands_route_past_the_serve_parser() {
    assert_eq!(
        parse_serve_args(args(&["remote", "inventory", "--json"])).unwrap(),
        None
    );
    assert_eq!(parse_serve_args(args(&["ping"])).unwrap(), None);
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--bogus"])).unwrap_err(),
        "unknown serve flag '--bogus'"
    );
}

#[test]
fn defaults_are_7681_http_loopback() {
    let options = parse_serve_args(args(&["--remote-serve"]))
        .unwrap()
        .unwrap();
    assert_eq!(
        options,
        ServeOptions {
            bind: ServeBind::Loopback,
            port: DEFAULT_PORT,
            https: false,
            public_host: None,
        }
    );
    assert_eq!(DEFAULT_PORT, 7681);
}

#[test]
fn spaced_and_equals_spellings_agree() {
    let spaced = parse_serve_args(args(&[
        "--remote-serve",
        "--bind",
        "this-computer",
        "--port",
        "9000",
        "--https",
    ]))
    .unwrap()
    .unwrap();
    let joined = parse_serve_args(args(&[
        "--remote-serve",
        "--bind=loopback",
        "--port=9000",
        "--https",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(spaced, joined);
    assert_eq!(
        spaced,
        ServeOptions {
            bind: ServeBind::Loopback,
            port: 9000,
            https: true,
            public_host: None,
        }
    );
}

#[test]
fn tailscale_bind_on_7681_and_loopback_on_18761() {
    let prod = parse_serve_args(args(&[
        "--remote-serve",
        "--bind",
        "tailscale",
        "--port",
        "7681",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(
        prod,
        ServeOptions {
            bind: ServeBind::Tailscale,
            port: 7681,
            https: true,
            public_host: None
        }
    );
    assert_eq!(
        serve_argv(&prod),
        args(&[
            "--remote-serve",
            "--bind",
            "tailscale",
            "--port",
            "7681",
            "--https"
        ])
    );
    let dev = parse_serve_args(args(&["--remote-serve", "--bind=loopback", "--port=18761"]))
        .unwrap()
        .unwrap();
    assert_eq!(dev.bind, ServeBind::Loopback);
    assert_eq!(dev.port, 18761);
    // Bare IP literals map by range; a LAN IP is rejected.
    let ip = parse_serve_args(args(&["--remote-serve", "--bind", "100.64.0.2"]))
        .unwrap()
        .unwrap();
    assert_eq!(ip.bind, ServeBind::Tailscale);
    assert!(parse_serve_args(args(&["--remote-serve", "--bind", "192.168.1.4"])).is_err());
}

#[test]
fn unknown_flags_are_rejected_public_host_accepted() {
    for bad in [
        &["--remote-serve", "--bind", "all"][..],
        &["--remote-serve", "--wat"][..],
        &["--remote-serve", "extra"][..],
    ] {
        assert!(parse_serve_args(args(bad)).is_err(), "{bad:?}");
    }
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--public-host", "x.example.com"]))
            .unwrap()
            .unwrap()
            .public_host,
        Some("x.example.com".to_string())
    );
    assert_eq!(
        parse_serve_args(args(&["--remote-serve", "--public-host=x.example.com"]))
            .unwrap()
            .unwrap()
            .public_host,
        Some("x.example.com".to_string())
    );
    assert!(parse_serve_args(args(&["--remote-serve", "--public-host"])).is_err());
    assert!(parse_serve_args(args(&["--remote-serve", "--public-host", "bad/host"])).is_err());
    // Tailscale bind defaults to HTTPS; explicit --no-https wins.
    assert!(
        parse_serve_args(args(&["--remote-serve", "--bind", "tailscale"]))
            .unwrap()
            .unwrap()
            .https
    );
    assert!(
        !parse_serve_args(args(&[
            "--remote-serve",
            "--bind",
            "tailscale",
            "--no-https"
        ]))
        .unwrap()
        .unwrap()
        .https
    );
}

#[test]
fn zero_duplicate_and_malformed_ports_are_rejected() {
    for bad in [
        &["--remote-serve", "--port", "0"][..],
        &["--remote-serve", "--port=0"][..],
        &["--remote-serve", "--port", "many"][..],
        &["--remote-serve", "--port", "-1"][..],
        &["--remote-serve", "--port", "9000", "--port", "9001"][..],
        &["--remote-serve", "--port=9000", "--port=9001"][..],
        &["--remote-serve", "--remote-serve"][..],
        &["--remote-serve", "--bind", "loopback", "--bind", "loopback"][..],
        &["--remote-serve", "--https", "--no-https"][..],
        &["--remote-serve", "--https", "--https"][..],
        &["--remote-serve", "--port"][..],
        &["--remote-serve", "--bind"][..],
    ] {
        assert!(parse_serve_args(args(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn serve_argv_is_validated_order_and_self_check() {
    let argv = serve_argv(&ServeOptions {
        bind: ServeBind::Loopback,
        port: 9000,
        https: true,
        public_host: Some("box.tail.ts.net".to_string()),
    });
    assert_eq!(
        parse_serve_args(argv.clone()).unwrap().unwrap(),
        ServeOptions {
            bind: ServeBind::Loopback,
            port: 9000,
            https: true,
            public_host: Some("box.tail.ts.net".to_string()),
        }
    );
    // Self-launch refused even before any launch seam runs.
    let current = std::env::current_exe().unwrap();
    let seen = std::sync::Mutex::new(false);
    let launcher = |_: &Path, _: &[OsString]| -> io::Result<ExitStatus> {
        *seen.lock().unwrap() = true;
        unreachable!("launcher must not run for self path")
    };
    let err = run_serve_with(&ServeOptions::default(), &current, &launcher).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(!*seen.lock().unwrap());
    assert!(is_self(&current));
}
