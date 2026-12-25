use super::*;

#[test]
fn only_the_chosen_names_and_ip_literals_may_ask() {
    let loopback = HostPolicy::loopback(7600);
    assert!(loopback.allows(Some("localhost:7600")));
    assert!(loopback.allows(Some("127.0.0.1:7600")));
    assert!(loopback.allows(Some("[::1]:7600")));
    assert!(!loopback.allows(Some("localhost:7601")));
    assert!(!loopback.allows(Some("localhost")));
    assert!(!loopback.allows(Some("evil.example:7600")));
    assert!(!loopback.allows(None));

    let tailnet = HostPolicy {
        names: vec![
            "localhost".into(),
            "100.64.12.34".into(),
            "box.tail.ts.net".into(),
        ],
        ..loopback.clone()
    };
    assert!(tailnet.allows(Some("100.64.12.34:7600")));
    assert!(tailnet.allows(Some("box.tail.ts.net:7600")));
    assert!(!tailnet.allows(Some("100.64.12.35:7600")));
    assert!(tailnet.allows(Some("127.0.0.1:7600")));

    let lan = HostPolicy {
        any_ip: true,
        ..loopback.clone()
    };
    assert!(lan.allows(Some("192.168.1.4:7600")));
    assert!(!lan.allows(Some("evil.example:7600")));

    let tls = HostPolicy {
        allow_default_port: true,
        ..tailnet.clone()
    };
    assert!(tls.allows(Some("box.tail.ts.net")));
    assert!(tls.allows(Some("box.tail.ts.net:443")));
    assert!(tls.allows(Some("box.tail.ts.net:7600")));
    assert!(!tls.allows(Some("evil.example:443")));
    assert!(!tls.allows(Some("evil.example")));
    assert!(!tls.allows(Some("box.tail.ts.net:8443")));
}

#[test]
fn the_machines_own_name_is_allowed_on_the_listeners_port_once_known() {
    let policy = HostPolicy::loopback(7600);
    let listener = policy.clone();
    assert!(!listener.allows(Some("box.tail1.ts.net:7600")));
    assert!(!listener.allows(Some(":7600")));
    policy.own.set("Box.tail1.ts.net.");
    for host in [
        "box.tail1.ts.net:7600",
        "BOX.Tail1.ts.net:7600",
        "box.tail1.ts.net.:7600",
        "box:7600",
        "Box:7600",
    ] {
        assert!(listener.allows(Some(host)), "{host}");
    }
    for host in [
        "box.tail1.ts.net",
        "box.tail1.ts.net:443",
        "box.tail1.ts.net:7601",
        "box",
        "box:80",
        "other.tail1.ts.net:7600",
        "tail1.ts.net:7600",
        "a.box.tail1.ts.net:7600",
        "evilbox.tail1.ts.net:7600",
        "box.tail1.ts.net.evil.example:7600",
        "box.evil.example:7600",
        "box.tail1.ts.net..:7600",
        "box.tail1:7600",
        ".:7600",
    ] {
        assert!(!listener.allows(Some(host)), "{host}");
    }
    // Later answers do not change a running listener.
    policy.own.set("new.tail1.ts.net");
    assert!(!listener.allows(Some("new.tail1.ts.net:7600")));

    let nameless = HostPolicy::loopback(7600);
    nameless.own.set(".");
    assert!(!nameless.allows(Some(".:7600")));

    let web = HostPolicy::loopback(80);
    web.own.set("box.tail1.ts.net");
    assert!(web.allows(Some("box")));
    assert!(web.allows(Some("box.tail1.ts.net:80")));
}

#[test]
fn the_refused_host_is_shown_escaped_and_short() {
    let html = refused_host_page(Some("<script>alert('1')</script>&\"x\""), "/app/");
    assert!(html.contains("&lt;script&gt;alert(&#39;1&#39;)&lt;/script&gt;&amp;&quot;x&quot;"));
    assert!(!html.contains("<script"));
    assert!(html.contains("--public-host &lt;name&gt;"));

    let long = refused_host_page(Some(&"a".repeat(300)), "/");
    assert!(long.contains(&format!("<code>{}…</code>", "a".repeat(60))));
    assert!(!long.contains(&"a".repeat(61)));
    assert!(!refused_host_page(None, "/").contains("Asked for"));
}

#[test]
fn try_again_stays_on_this_host() {
    for (path, link) in [
        ("/app/", "/app/"),
        ("/", "/"),
        ("//evil.example/x", "/evil.example/x"),
        ("/\\/evil.example", "/evil.example"),
        ("https://evil.example", "/https://evil.example"),
        ("/a\"><b>", "/a&quot;&gt;&lt;b&gt;"),
    ] {
        let html = refused_host_page(None, path);
        let expected = format!("<a href=\"{link}\">Try again</a>");
        assert!(html.contains(&expected), "{path}: {html}");
    }
}

#[test]
fn only_urls_a_person_opens_get_a_page() {
    let page = |path, status| dead_end_page(path, status, "Why <b>");
    assert!(page("/nope", StatusCode::NOT_FOUND)
        .unwrap()
        .contains("Why &lt;b&gt;"));
    assert!(page("/proxy/3000/", StatusCode::BAD_GATEWAY)
        .unwrap()
        .contains("local server"));
    assert!(page("/api/app/download/x", StatusCode::NOT_FOUND)
        .unwrap()
        .contains("download again"));
    assert!(page("/api/me", StatusCode::UNAUTHORIZED).is_none());
    assert!(page("/scheme/tyller-pty/x", StatusCode::NOT_FOUND).is_none());

    let mut headers = HeaderMap::new();
    assert!(!wants_page(&headers));
    headers.insert(ACCEPT, "*/*".parse().unwrap());
    assert!(!wants_page(&headers));
    headers.insert(ACCEPT, "text/html,application/xhtml+xml".parse().unwrap());
    assert!(wants_page(&headers));
}

#[test]
fn an_installed_app_is_named_for_the_machine_the_browser_asked() {
    let system = || Some("Desk-Box.local".to_string());
    assert_eq!(machine_name(Some("box.tail1234.ts.net"), system()), "box");
    assert_eq!(
        machine_name(Some("Box.tail1234.ts.net:18761"), system()),
        "box"
    );
    assert_eq!(machine_name(Some("desk-box:18761"), system()), "desk-box");
    for by_address in [
        "127.0.0.1:18761",
        "[::1]:18761",
        "localhost:18761",
        "100.64.12.34",
    ] {
        assert_eq!(
            machine_name(Some(by_address), system()),
            "Desk-Box",
            "{by_address}"
        );
    }
    assert_eq!(machine_name(None, None), "Tyller");
}

#[test]
fn the_manifest_installs_the_app_for_one_host() {
    let manifest = manifest_json("box");
    assert_eq!(manifest["name"], "Tyller · box");
    assert_eq!(manifest["short_name"], "box");
    assert_eq!(manifest["id"], "/app/");
    assert_eq!(manifest["start_url"], "/app/");
    assert_eq!(manifest["scope"], "/");
    assert_eq!(manifest["display"], "standalone");
    assert_eq!(manifest["background_color"], "#141414");
    assert_eq!(manifest["theme_color"], "#141414");
    let icons = manifest["icons"].as_array().unwrap();
    for icon in icons {
        let src = icon["src"].as_str().unwrap();
        assert!(asset_key(src).is_some(), "{src} is not served");
    }
    assert!(icons.iter().any(|i| i["sizes"] == "192x192"));
    assert!(icons
        .iter()
        .any(|i| i["sizes"] == "512x512" && i["purpose"] == "maskable"));
    let shortcuts: Vec<_> = manifest["shortcuts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["url"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(shortcuts, ["/app/", "/monitor"]);
}

#[test]
fn the_listed_public_files_are_served_and_nothing_else_at_the_root() {
    assert_eq!(
        asset_key("/icons/icon-512-maskable.png"),
        Some("icons/icon-512-maskable.png".into())
    );
    assert_eq!(asset_key("/icons/other.png"), None);
    assert_eq!(
        cache_control("/icons/icon-192.png"),
        "public, max-age=86400"
    );
    assert_eq!(asset_key("/logo.png"), Some("logo.png".into()));
    assert_eq!(
        asset_key("/notification.mp3"),
        Some("notification.mp3".into())
    );
    assert_eq!(asset_key("/theme-boot.js"), Some("theme-boot.js".into()));
    assert_eq!(
        asset_key("/licenses/terminal-symbols.txt"),
        Some("licenses/terminal-symbols.txt".into())
    );
    for bad in [
        "/remote-relay.html",
        "/settings.html",
        "/index.html",
        "/remote-runtime.js",
        "/licenses/",
        "/licenses/../web-index.html",
        "/licenses/%2e%2e/web-index.html",
        "/licenses/a/b.txt",
        "/licenses/.hidden",
        "/.logo.png",
        "/logo.png/x",
    ] {
        assert_eq!(asset_key(bad), None, "{bad}");
    }
    assert_eq!(content_type("logo.png"), "image/png");
    assert_eq!(content_type("notification.mp3"), "audio/mpeg");
    assert_eq!(content_type("licenses/x.txt"), "text/plain; charset=utf-8");
    assert!(!is_immutable("/logo.png"));
    assert_eq!(cache_control("/logo.png"), "public, max-age=86400");
    assert_eq!(cache_control("/theme-boot.js"), "no-store");
    assert_eq!(cache_control("/monitor"), "no-store");
}

#[test]
fn only_the_page_and_hashed_assets_map_to_files() {
    assert_eq!(asset_key("/monitor"), Some("web-index.html".into()));
    assert_eq!(asset_key("/monitor/"), Some("web-index.html".into()));
    // The page has one address; the bundle's file name is not one.
    assert_eq!(asset_key("/web-index.html"), None);
    assert_eq!(asset_key("/"), None);
    assert_eq!(
        asset_key("/assets/index-a1b2.js"),
        Some("assets/index-a1b2.js".into())
    );
    assert_eq!(
        asset_key("/assets/fonts/mono.woff2"),
        Some("assets/fonts/mono.woff2".into())
    );
    for bad in [
        "/index.html",
        "/settings.html",
        "/assets/",
        "/assets/../web-index.html",
        "/assets/%2e%2e/x",
        "/assets/a%2Fb.js",
        "/assets/C:/x.js",
        "/assets/.env",
        "/../dist/web-index.html",
        "/api/tabs",
    ] {
        assert_eq!(asset_key(bad), None, "{bad}");
    }
}

#[test]
fn cookies_are_found_by_name_and_post_checks_are_strict() {
    let mut headers = HeaderMap::new();
    headers.insert(
        hyper::header::COOKIE,
        "other=1; tyller_remote=abc; third=2".parse().unwrap(),
    );
    assert_eq!(cookie(&headers, DEVICE_COOKIE).as_deref(), Some("abc"));
    assert_eq!(cookie(&headers, "missing"), None);

    headers.insert(hyper::header::HOST, "box.tail.ts.net:7600".parse().unwrap());
    headers.insert(ORIGIN, "https://box.tail.ts.net:7600".parse().unwrap());
    assert!(same_origin(&headers));
    headers.insert(ORIGIN, "http://box.tail.ts.net:7600".parse().unwrap());
    assert!(same_origin(&headers));
    headers.insert(ORIGIN, "https://evil.example".parse().unwrap());
    assert!(!same_origin(&headers));
    assert!(!same_origin(&HeaderMap::new()));

    headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert!(is_cross_site(&headers));
    headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
    assert!(!is_cross_site(&headers));

    let mut post = HeaderMap::new();
    assert!(!remote_header_present(&post));
    post.insert(REMOTE_HEADER, "1".parse().unwrap());
    assert!(remote_header_present(&post));
}

#[test]
fn html_is_never_cached_and_assets_are_immutable() {
    assert!(!is_immutable("/monitor"));
    assert!(is_immutable("/assets/x.js"));
    assert_eq!(
        content_type("assets/x.js"),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(content_type("core.wasm"), "application/wasm");
    assert!(CSP.contains("frame-ancestors 'none'"));
    assert!(!CSP.contains("'unsafe-eval'"), "only wasm-unsafe-eval");
}
