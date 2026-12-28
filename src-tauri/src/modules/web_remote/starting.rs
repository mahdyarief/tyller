//! Starting the listener.

use super::*;

/// Asks Tailscale for this machine's name until it answers. `None` once the
/// listener stopped.
pub(super) async fn learn_own_name<F>(
    ask: impl Fn() -> F,
    stopped: &mut watch::Receiver<bool>,
) -> Option<String>
where
    F: std::future::Future<Output = Result<String, String>>,
{
    let mut wait = Duration::from_secs(2);
    loop {
        tokio::select! {
            _ = stopped.changed() => return None,
            answer = ask() => match answer {
                Ok(name) => return Some(name),
                Err(error) => log::debug!("no Tailscale name yet: {error}"),
            },
        }
        tokio::select! {
            _ = stopped.changed() => return None,
            _ = tokio::time::sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// Starts (or restarts) the listener. Shared by the Settings command and the
/// `--remote-serve` flag, which has no window in front of it.
pub(super) async fn start_listener(
    app: &tauri::AppHandle,
    state: &WebRemoteState,
    bind: RemoteBind,
    port: u16,
    allow_plain_lan: bool,
    https: bool,
    public_host: Option<String>,
) -> Result<RemoteAccessInfo, StartError> {
    // `tailscale serve` terminates TLS on 443 and proxies to the listener,
    // which this bind puts on the tailnet address, never on loopback.
    let https = https && bind == RemoteBind::Tailscale;
    if let Some(running) = state.running.lock().unwrap().as_ref() {
        if running.bind == bind
            && running.port == port
            && running.allow_plain_lan == allow_plain_lan
            && running.https == https
        {
            return Ok(running.info());
        }
    }
    let mut extra_names = Vec::new();
    let mut public_urls = None;
    let mut serve_claimed = false;
    let mut own_name = None;
    if https {
        let ip = server::tailscale_ipv4().ok_or(StartError::NoAddress)?;
        let dns = https::magic_dns().await?.ok_or(StartError::NoDns)?;
        let target = format!("http://{ip}:{port}");
        let legacy = format!("http://127.0.0.1:{port}");
        match https::claim(&target, &dns, &[target.as_str(), legacy.as_str()]).await? {
            https::ClaimOutcome::Claimed => serve_claimed = true,
            https::ClaimOutcome::AdoptedReadOnly => {
                // Pre-existing verified 443 proxy: never modify or release
                // 443 (or any other port, e.g. an unrelated 18080 serve).
                serve_claimed = false;
            }
        }
        public_urls = Some(vec![format!("https://{dns}/monitor")]);
        own_name = Some(dns.clone());
        extra_names.push(dns);
    }
    // A reverse proxy in front (a Cloudflare Tunnel) asks for this name on 443.
    if let Some(name) = public_host {
        public_urls = Some(vec![format!("https://{name}/monitor")]);
        extra_names.push(name);
    }
    // Restarting: every existing stream ends with the old listener.
    if let Some(old) = state.running.lock().unwrap().take() {
        let _ = old.stop.send(true);
    }
    let bound = server::bind(bind, port, allow_plain_lan, extra_names, https).await?;
    let own = bound.hosts.own.clone();
    // A public address stands alone; otherwise the name joins the IP address.
    let show_name = public_urls.is_none();
    let urls = public_urls.unwrap_or(bound.urls);
    let (stop, stopped) = watch::channel(false);
    let viewers = Arc::new(AtomicUsize::new(0));
    let mut relay =
        app::sessions::SessionManager::new(Arc::new(app::sessions::AppRelayHost(app.clone())));
    // Keep counting through listener restarts while old streams drain.
    relay.pages = state.pages.clone();
    let relay = Arc::new(relay);
    if let Some(old_relay) = state.relay_sessions.lock().unwrap().replace(relay.clone()) {
        old_relay.close_all();
    }
    if let Some(hook) = state.retire_hook.lock().unwrap().clone() {
        relay.set_on_retired(hook);
    }
    app::sessions::spawn_reaper(relay.clone(), state.devices(), stopped.clone());
    let staging_base = app
        .path()
        .app_cache_dir()
        .map(|dir| dir.join("web-uploads"))
        .unwrap_or_else(|_| std::env::temp_dir().join("tyller-web-uploads"));
    let transfers = Arc::new(app::transfers::Transfers::new(
        Arc::new(app::upload::UploadState::new(
            staging_base,
            Arc::new(app::upload::AppTransferHost(app.clone())),
        )),
        Arc::new(app::download::DownloadGrants::default()),
    ));
    // A previous run may have left staging folders behind.
    transfers.uploads.clear_all();
    if let Some(old) = state.transfers.lock().unwrap().replace(transfers.clone()) {
        old.uploads.clear_all();
    }
    app::transfers::spawn_sweeper(transfers.clone(), state.devices(), stopped.clone());
    let deps = Deps {
        assets: Arc::new(server::BundledAssets(app.clone())),
        #[cfg(test)]
        tabs: state.tabs.clone(),
        hosts: bound.hosts.clone(),
        viewers: viewers.clone(),
        devices: state.devices(),
        pairing: state.pairing.clone(),
        sessions: Arc::new(stream::AppSessions(app.clone())),
        limits: Arc::new(stream::StreamLimits::default()),
        #[cfg(test)]
        events: Arc::new(server::tests::NoEvents),
        https,
        relay: Some(relay),
        schemes: Some(Arc::new(app::schemes::AppSchemeHandler(app.clone()))),
        ports: Some(Arc::new(app::proxy::AppPortAllowlist(app.clone()))),
        audit: Some(state.audit.clone()),
        rate_limit: Some(state.rate_limit.clone()),
        transfers: Some(transfers),
        access: state.access(),
        documents: state.documents.clone(),
        qa_pairing_code: if bind == RemoteBind::Loopback {
            server::qa_pairing_code_from_env()
        } else {
            None
        },
        qa_space_ids: if bind == RemoteBind::Loopback {
            server::qa_space_ids_from_env()
        } else {
            Default::default()
        },
    };
    // Disclosed QA fixture (Phase 4.3): seed the env-gated code when the
    // listener binds loopback. Never armed on a non-loopback bind.
    if let Some(code) = deps.qa_pairing_code.as_deref() {
        if state.pairing.seed(code) {
            log::info!("QA pairing code seeded for loopback listener");
        }
    }
    let running = Running {
        bind,
        port: bound.port,
        urls,
        allow_plain_lan,
        https,
        viewers,
        stop,
        serve_claimed,
        _serve: serve_claimed.then_some(()),
    };
    let info = running.info();
    let mut name_stopped = stopped.clone();
    tauri::async_runtime::spawn(server::accept_loop(bound.listener, deps, stopped));
    *state.running.lock().unwrap() = Some(running);
    if let Some(name) = own_name {
        own.set(&name);
    } else if bind != RemoteBind::Loopback {
        let app = app.clone();
        let port = bound.port;
        tauri::async_runtime::spawn(async move {
            let Some(name) = learn_own_name(
                || async {
                    https::magic_dns()
                        .await?
                        .ok_or_else(|| StartError::NoDns.message())
                },
                &mut name_stopped,
            )
            .await
            else {
                return;
            };
            own.set(&name);
            if !show_name {
                return;
            }
            let state = app.state::<WebRemoteState>();
            let info = {
                let mut running = state.running.lock().unwrap();
                // Stopping happens under this lock: not stopped means ours.
                let Some(running) = running.as_mut().filter(|_| !*name_stopped.borrow()) else {
                    return;
                };
                running.urls.push(format!("http://{name}:{port}/monitor"));
                running.info()
            };
            emit_status(&app, &info);
        });
    }
    if is_headless() && !state.devices().has_full_access() {
        if let Some(url) = info.urls.first() {
            let code = state.pairing.start_full();
            // Lost the only full-access device? Its owner removes it from
            // remote-devices.json while Tyller is stopped, then restarts.
            println!("Pair the first device: {url}#pair={code} (full access, once, 10 minutes)");
        }
    }
    log::info!("remote access listening on port {}", info.port.unwrap_or(0));
    emit_status(app, &info);
    Ok(info)
}
