use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

/// 16 random bytes as hex, from `/dev/urandom` (no dependency for this).
pub(super) fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = file.read_exact(&mut bytes);
    } else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        bytes[..8].copy_from_slice(&(now as u64).to_le_bytes());
        bytes[8..].copy_from_slice(&(std::process::id() as u64).to_le_bytes());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes `control.json` (0600) where the app and `tyller-cli` look.
pub fn write_descriptor(path: &Path, address: &Path, token: &str) -> io::Result<()> {
    write_descriptor_with(path, address, token, "")
}

/// The same, with the pty instance id a saved layout matches on.
pub fn write_descriptor_with(
    path: &Path,
    address: &Path,
    token: &str,
    instance: &str,
) -> io::Result<()> {
    let body = json!({
        "protocol": PROTOCOL,
        "address": address.to_string_lossy(),
        "token": token,
        "pid": std::process::id(),
        "app_version": env!("CARGO_PKG_VERSION"),
        "host": true,
        "instance": instance,
    });
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_vec(&body).map_err(io::Error::other)?)?;
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&temp, path)
}

/// Listens on `path` until the process ends. Each accepted connection is
/// served on its own thread; a `follow` connection lives until it breaks.
pub fn listen(path: &Path, control: Arc<Control>) -> io::Result<UnixListener> {
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let accept = listener.try_clone()?;
    std::thread::Builder::new()
        .name("tyller-host-control".into())
        .spawn(move || {
            for stream in accept.incoming().flatten() {
                if !owns_peer(&stream) {
                    eprintln!("tyller-agent host: refused control peer");
                    continue;
                }
                let control = control.clone();
                let _ = std::thread::Builder::new()
                    .name("tyller-host-control-client".into())
                    .spawn(move || {
                        let _ = serve(stream, control);
                    });
            }
        })?;
    Ok(listener)
}
