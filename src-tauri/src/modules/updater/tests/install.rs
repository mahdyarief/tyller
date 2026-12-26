use super::install_on_blocking_pool;

#[tokio::test]
async fn native_installer_runs_off_the_async_worker_and_reports_errors() {
    let caller = std::thread::current().id();
    let result = install_on_blocking_pool(move || {
        assert_ne!(std::thread::current().id(), caller);
        Err("installation failed".into())
    })
    .await;
    assert_eq!(
        result.as_ref().map_err(String::as_str),
        Err("installation failed")
    );

    let error = install_on_blocking_pool(|| panic!("installer panic"))
        .await
        .unwrap_err();
    assert!(error.starts_with("Installer task failed:"));
}

#[tokio::test]
async fn the_native_check_expires_and_the_returned_download_has_its_own_deadline() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tauri_plugin_updater::UpdaterExt;

    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({"pubkey":"fixture", "dangerousInsecureTransportProtocol": true}),
    );
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    let endpoint = |listener: &TcpListener| {
        let url = format!("http://{}/release", listener.local_addr().unwrap());
        app.updater_builder()
            .no_proxy()
            .endpoints(vec![url.parse().unwrap()])
            .unwrap()
    };

    let stalled = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        super::check_native(endpoint(&stalled), Duration::from_millis(150)),
    )
    .await
    .expect("the updater must apply its metadata timeout");
    assert!(matches!(result, Err(tauri_plugin_updater::Error::Reqwest(ref e)) if e.is_timeout()));

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let builder = endpoint(&listener);
    let response = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; 2048];
        assert!(socket.read(&mut request).unwrap() > 0);
        let body =
            r#"{"version":"99.0.0","url":"https://example.invalid/package","signature":"fixture"}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let update = super::check_native(builder, Duration::from_secs(3))
        .await
        .unwrap()
        .unwrap();
    response.join().unwrap();
    assert_eq!(update.timeout, Some(Duration::from_secs(600)));
}

#[test]
fn only_an_install_of_ours_is_replaced_and_package_installs_get_their_command() {
    use super::{install_kind, update_command, InstallKind};
    use std::path::Path;
    use tauri::utils::config::BundleType;

    let exe = Path::new("/usr/bin/tyller");
    // npm wins over whatever stamp the released program carries.
    assert_eq!(
        install_kind(true, Some(BundleType::Nsis), true, exe),
        InstallKind::Npm
    );
    assert_eq!(
        install_kind(false, Some(BundleType::Nsis), false, exe),
        InstallKind::Managed
    );
    assert_eq!(
        install_kind(false, Some(BundleType::AppImage), true, exe),
        InstallKind::Managed
    );
    // The AppImage program copied out of its image is a hand copy.
    assert_eq!(
        install_kind(false, Some(BundleType::AppImage), false, exe),
        InstallKind::Copy
    );
    assert_eq!(
        install_kind(false, Some(BundleType::App), false, exe),
        InstallKind::Copy
    );
    assert_eq!(
        install_kind(
            false,
            Some(BundleType::App),
            false,
            Path::new("/Applications/Tyller.app/Contents/MacOS/tyller")
        ),
        InstallKind::Managed
    );
    assert_eq!(
        install_kind(false, Some(BundleType::Deb), false, exe),
        InstallKind::Deb
    );
    assert_eq!(install_kind(false, None, false, exe), InstallKind::Copy);

    assert_eq!(
        update_command(InstallKind::Npm, "1.0.1").as_deref(),
        Some("npm install -g tyller@1.0.1")
    );
    assert!(update_command(InstallKind::Deb, "1.0.1")
        .unwrap()
        .starts_with("sudo apt install ./Tyller_1.0.1_"));
    assert!(update_command(InstallKind::Rpm, "1.0.1")
        .unwrap()
        .starts_with("sudo dnf install ./Tyller-1.0.1-1."));
    assert_eq!(update_command(InstallKind::Copy, "1.0.1"), None);
    assert_eq!(update_command(InstallKind::Managed, "1.0.1"), None);
}

/// The whole update path against a local release: `latest.json` as the release
/// workflow writes it, an artifact signed with a throwaway key made for this
/// test (its private half was deleted), and an app whose config trusts that key.
#[tokio::test]
async fn a_signed_update_is_found_and_verified_and_a_tampered_one_is_refused() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;
    use tauri::test::{mock_builder, mock_context, noop_assets};
    use tauri_plugin_updater::UpdaterExt;

    const ARTIFACT: &[u8] = include_bytes!("fixtures/update.bin");
    const SIGNATURE: &str = include_str!("fixtures/update.bin.sig");
    const PUBLIC_KEY: &str = include_str!("fixtures/throwaway.key.pub");

    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        serde_json::json!({"pubkey": PUBLIC_KEY.trim(), "dangerousInsecureTransportProtocol": true}),
    );
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let manifest = serde_json::json!({
        "version": "1.0.1",
        "notes": "notes",
        "platforms": { tauri_plugin_updater::target().unwrap(): {
            "signature": SIGNATURE.trim(),
            "url": format!("{base}/Tyller.AppImage"),
        }},
    })
    .to_string();
    // Serves the manifest, the artifact, then the manifest and a changed artifact.
    std::thread::spawn(move || {
        let mut tampered = ARTIFACT.to_vec();
        tampered[0] ^= 1;
        let bodies = [
            manifest.as_bytes(),
            ARTIFACT,
            manifest.as_bytes(),
            &tampered,
        ];
        for body in bodies {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            assert!(socket.read(&mut request).unwrap() > 0);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(body).unwrap();
        }
    });
    let check = || {
        let builder = app
            .updater_builder()
            .no_proxy()
            .endpoints(vec![format!("{base}/latest.json").parse().unwrap()])
            .unwrap();
        super::check_native(builder, Duration::from_secs(3))
    };

    let update = check().await.unwrap().expect("1.0.1 is newer");
    assert_eq!(update.version, "1.0.1");
    assert_eq!(update.download(|_, _| {}, || {}).await.unwrap(), ARTIFACT);

    let update = check().await.unwrap().expect("1.0.1 is newer");
    let refused = update.download(|_, _| {}, || {}).await.unwrap_err();
    assert!(
        matches!(refused, tauri_plugin_updater::Error::Minisign(_)),
        "{refused}"
    );
}
