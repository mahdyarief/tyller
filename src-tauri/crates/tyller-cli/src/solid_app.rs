//! Integrator-owned verified Solid sibling-app resolution (P2-D handoff).
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Resolve only a verified Solid sibling app next to the running binary.
pub(crate) fn solid_app_path() -> io::Result<PathBuf> {
    solid_app_path_from(std::env::current_exe().ok().as_deref())
}

fn solid_app_path_from(exe: Option<&Path>) -> io::Result<PathBuf> {
    let exe =
        exe.ok_or_else(|| io::Error::new(ErrorKind::NotFound, "current executable is unknown"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "executable has no directory"))?;
    for name in ["tyller-solid2", "tyller"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        ErrorKind::NotFound,
        "verified Solid sibling app not found",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_missing_sibling() {
        assert!(solid_app_path_from(Some(Path::new("/nonexistent-dir/tyller-cli"))).is_err());
    }
}
