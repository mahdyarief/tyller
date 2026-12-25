use super::*;

#[test]
fn a_files_folder_is_its_parent_in_its_own_spelling() {
    assert_eq!(
        parent_of(r"D:\site\index.html").as_deref(),
        Some(r"D:\site")
    );
    assert_eq!(parent_of(r"D:\index.html").as_deref(), Some(r"D:\"));
    assert_eq!(
        parent_of("/home/me/site/index.html").as_deref(),
        Some("/home/me/site")
    );
    assert_eq!(parent_of("/index.html").as_deref(), Some("/"));
}

fn site() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<body>home</body>").unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs").join("guide.md"), "# guide").unwrap();
    std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
    std::fs::write(dir.path().join("id_rsa"), "key").unwrap();
    let root = backend_for(&WorkspaceEnv::Local)
        .canonicalize(dir.path().to_str().unwrap())
        .unwrap();
    (dir, root)
}

fn get(root: &str, path: &str) -> Result<Served, Failure> {
    let segments = http::request_segments(path).ok_or(Failure::NotFound)?;
    read_target(root, &WorkspaceEnv::Local, path, &segments)
}

#[test]
fn a_folder_serves_its_index_and_lists_a_folder_without_one() {
    let (_dir, root) = site();
    assert!(matches!(get(&root, "/"), Ok(Served::File { name, .. }) if name == "index.html"));
    assert!(matches!(get(&root, "/docs"), Ok(Served::Redirect(to)) if to == "/docs/"));
    match get(&root, "/docs/") {
        Ok(Served::Listing(html)) => assert!(html.contains("guide.md")),
        _ => panic!("expected a listing"),
    }
    assert!(matches!(get(&root, "/missing.js"), Err(Failure::NotFound)));
}

fn raw_get(port: u16, host: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn a_server_takes_the_first_free_port_from_the_base_port() {
    tauri::async_runtime::block_on(async {
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        // Below the range systems give out for port 0. Nothing here closes a
        // port and expects it back: a child that another test forks keeps a
        // copy of the socket until exec, so the port stays taken for a moment.
        let start = 20_000 + (std::process::id() % 10_000) as u16;
        let held = bind_from(address, start).await.unwrap();
        let base = held.local_addr().unwrap().port();
        if base != start {
            let taken = tokio::net::TcpListener::bind((address, start)).await;
            assert!(taken.is_err(), "{start} was free, but {base} was used");
        }
        let next = bind_from(address, base).await.unwrap();
        let port = next.local_addr().unwrap().port();
        assert!(port > base && port < base + PORT_TRIES, "{base} -> {port}");
    });
}

#[test]
fn the_server_answers_its_own_host_and_refuses_others() {
    let (_dir, root) = site();
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = watch::channel(false);
    let (_version, version) = watch::channel(0u64);
    let site = Arc::new(Site {
        root,
        workspace: WorkspaceEnv::Local,
        port,
        lan: false,
        version,
    });
    tauri::async_runtime::spawn(accept_loop(listener, site, stopped));

    let ok = raw_get(port, &format!("localhost:{port}"), "/");
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    assert!(ok.to_ascii_lowercase().contains("cache-control: no-store"));
    assert!(!ok
        .to_ascii_lowercase()
        .contains("access-control-allow-origin"));
    assert!(ok.contains("home<script src=\"/__tyller/live-reload.js\"></script></body>"));

    let rebound = raw_get(port, &format!("evil.example:{port}"), "/");
    assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
    let escaped = raw_get(port, &format!("localhost:{port}"), "/../x");
    assert!(escaped.starts_with("HTTP/1.1 404"), "{escaped}");
    let version = raw_get(port, &format!("localhost:{port}"), "/__tyller/reload?v=");
    assert!(version.ends_with("\r\n\r\n0"), "{version}");
    let _ = stop.send(true);
}

#[test]
fn secrets_are_never_served() {
    let (_dir, root) = site();
    assert!(get(&root, "/.env").is_err());
    assert!(matches!(get(&root, "/id_rsa"), Err(Failure::Refused)));
}

#[test]
fn home_folders_on_a_server_are_not_sites() {
    assert!(is_remote_home("/root"));
    assert!(is_remote_home("/home/me"));
    assert!(is_remote_home("/Users/me"));
    assert!(!is_remote_home("/home/me/site"));
    assert!(!is_remote_home("/srv/www"));
}
