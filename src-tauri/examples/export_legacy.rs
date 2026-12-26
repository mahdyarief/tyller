//! Offline one-time private export of an explicit, isolated legacy Terax AI copy.
//!
//! Usage: `export_legacy <isolated-legacy-copy-dir> <fresh-private-output-dir>`
//!
//! Reads only the given source copy (never a live app data directory), never
//! deletes anything, never follows symlinks, and never reads `terax-settings*`, `tyller-settings*`
//! or `secrets*`. The output must not exist yet; on unix it is created 0700
//! with files 0600. Other platforms fail closed.

#[cfg(not(unix))]
fn main() {
    eprintln!("export_legacy: unsupported OS; refusing to export (unix only)");
    std::process::exit(1);
}

#[cfg(unix)]
fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match export::run_cli(&args) {
        Ok(summary) => println!("{summary}"),
        Err(error) => {
            eprintln!("export_legacy: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(unix)]
#[path = "export_legacy/export/mod.rs"]
mod export;
