//! Binding the listener and accepting its connections.

use super::super::StartError;
use super::*;

pub(crate) async fn accept_loop(
    listener: tokio::net::TcpListener,
    deps: Deps,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        let (stream, peer) = tokio::select! {
            _ = stopped.changed() => break,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => continue,
            },
        };
        let deps = deps.clone();
        let mut stopped = stopped.clone();
        tauri::async_runtime::spawn(async move {
            let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                let mut request = request.map(socket_body);
                request.extensions_mut().insert(PeerAddr(peer));
                let deps = deps.clone();
                async move { Ok::<_, Infallible>(respond(&deps, request).await) }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::select! {
                _ = connection => {}
                _ = stopped.changed() => {}
            }
        });
    }
}

/// This machine's IPv4 on `100.64.0.0/10`, when Tailscale is up. Connecting a
/// UDP socket sends nothing.
pub fn tailscale_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("100.100.100.100:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_tailscale(ip) => Some(ip),
        _ => None,
    }
}

pub fn is_tailscale(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

/// The address this machine uses for the default route, when it is not
/// loopback or a Tailscale one.
fn lan_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() && !is_tailscale(ip) => {
            Some(ip)
        }
        _ => None,
    }
}

pub(crate) struct Bound {
    pub listener: tokio::net::TcpListener,
    pub port: u16,
    pub hosts: HostPolicy,
    pub urls: Vec<String>,
}

/// Opens the listener where `bind` says, and works out the Host names and
/// URLs that go with it.
pub(in crate::modules::web_remote) async fn bind(
    bind: RemoteBind,
    port: u16,
    allow_plain_lan: bool,
    extra_names: Vec<String>,
    https: bool,
) -> Result<Bound, StartError> {
    let (address, mut names) = match bind {
        RemoteBind::Loopback => (
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            vec!["localhost".to_string(), "127.0.0.1".into(), "[::1]".into()],
        ),
        RemoteBind::Tailscale => {
            let ip = tailscale_ipv4().ok_or(StartError::NoAddress)?;
            (
                IpAddr::V4(ip),
                vec!["localhost".to_string(), ip.to_string(), "[::1]".into()],
            )
        }
        RemoteBind::All => {
            if !allow_plain_lan {
                return Err(
                    "Binding every interface over plain HTTP needs its own opt-in."
                        .to_string()
                        .into(),
                );
            }
            (
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                vec!["localhost".to_string(), "127.0.0.1".into(), "[::1]".into()],
            )
        }
    };
    names.extend(extra_names.iter().cloned());
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(address, port))
        .await
        .map_err(|error| {
            if bind == RemoteBind::Tailscale && error.kind() == std::io::ErrorKind::AddrNotAvailable
            {
                StartError::NoAddress
            } else {
                StartError::Permanent(format!("Could not listen on {address}:{port}: {error}"))
            }
        })?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let scheme = if https { "https" } else { "http" };
    let mut urls = match bind {
        RemoteBind::Loopback | RemoteBind::All => {
            vec![format!("{scheme}://localhost:{port}/monitor")]
        }
        RemoteBind::Tailscale => {
            vec![format!("{scheme}://{address}:{port}/monitor")]
        }
    };
    if bind == RemoteBind::All {
        if let Some(ip) = lan_ipv4() {
            urls.push(format!("http://{ip}:{port}/monitor"));
        }
    }
    let hosts = HostPolicy {
        port,
        names,
        any_ip: bind == RemoteBind::All,
        // `tailscale serve` and a public host's proxy both answer on 443.
        allow_default_port: https || !extra_names.is_empty(),
        own: http_rules::OwnName::default(),
    };
    Ok(Bound {
        listener,
        port,
        hosts,
        urls,
    })
}
