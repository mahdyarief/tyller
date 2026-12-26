use super::*;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| arg.to_string()).collect()
}

#[test]
fn remote_serve_defaults_to_loopback_on_the_usual_port() {
    let options = parse_serve_args(args(&["--remote-serve"]));
    assert!(options.enabled);
    assert_eq!(options.bind, RemoteBind::Loopback);
    assert_eq!(options.port, DEFAULT_PORT);
    assert!(options.https);
    assert!(!parse_serve_args(args(&["--remote-serve", "--no-https"])).https);
}

#[test]
fn the_bind_and_port_follow_the_flags() {
    let options = parse_serve_args(args(&[
        "--remote-serve",
        "--bind",
        "tailscale",
        "--port",
        "7681",
    ]));
    assert_eq!(options.bind, RemoteBind::Tailscale);
    assert_eq!(options.port, 7681);
    assert_eq!(options.port, DEFAULT_PORT);

    let dev = parse_serve_args(args(&[
        "--remote-serve",
        "--bind",
        "loopback",
        "--port",
        "18761",
    ]));
    assert_eq!(dev.bind, RemoteBind::Loopback);
    assert_eq!(dev.port, 18761);

    // Bare IP literals map by range; a LAN IP keeps the default bind.
    assert_eq!(
        parse_serve_args(args(&["--bind", "100.64.0.2"])).bind,
        RemoteBind::Tailscale
    );
    assert_eq!(
        parse_serve_args(args(&["--bind", "192.168.1.4"])).bind,
        RemoteBind::Loopback
    );

    let joined = parse_serve_args(args(&["--remote-serve", "--bind=all", "--port=9000"]));
    assert_eq!(joined.bind, RemoteBind::All);
    assert_eq!(joined.port, 9000);
}

#[test]
fn a_public_host_is_a_bare_host_name() {
    let spaced = parse_serve_args(args(&["--public-host", "Tyller.Example.com."]));
    assert_eq!(spaced.public_host.as_deref(), Some("tyller.example.com"));
    let joined = parse_serve_args(args(&["--public-host=tyller.nimb.us.ci"]));
    assert_eq!(joined.public_host.as_deref(), Some("tyller.nimb.us.ci"));
    for bad in [
        "https://x.com",
        "x.com:443",
        "x.com/monitor",
        "-x.com",
        "a..b",
        "",
    ] {
        let options = parse_serve_args(args(&["--public-host", bad]));
        assert_eq!(options.public_host, None, "{bad}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_own_name_is_asked_for_until_tailscale_answers_or_the_listener_stops() {
    let asked = AtomicUsize::new(0);
    let (stop, mut stopped) = watch::channel(false);
    // Not ready twice, then slow.
    let name = learn_own_name(
        || async {
            if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2 {
                return Err("not running".to_string());
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
            Ok("box.tail1.ts.net".to_string())
        },
        &mut stopped,
    )
    .await;
    assert_eq!(name.as_deref(), Some("box.tail1.ts.net"));
    assert_eq!(asked.into_inner(), 3);

    // No Tailscale: a stopped listener ends the asking.
    let (none, ()) = tokio::join!(
        learn_own_name(|| async { Err("no tailscale".to_string()) }, &mut stopped),
        async {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let _ = stop.send(true);
        }
    );
    assert_eq!(none, None);
}

#[test]
fn pairing_needs_a_running_listener() {
    let state = WebRemoteState::default();
    assert!(state.start_pairing().is_err());
}

#[test]
fn a_missing_or_unknown_value_keeps_the_default() {
    let options = parse_serve_args(args(&["--bind", "carrier-pigeon", "--port", "many"]));
    assert!(!options.enabled);
    assert_eq!(options.bind, RemoteBind::Loopback);
    assert_eq!(options.port, DEFAULT_PORT);
}
