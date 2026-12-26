use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub(super) enum SourceKind {
    Missing,
    Symlink,
    Dir,
    File,
    Other,
}

pub(super) fn source_kind(path: &Path) -> Result<SourceKind, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let file_type = metadata.file_type();
            Ok(if file_type.is_symlink() {
                SourceKind::Symlink
            } else if file_type.is_dir() {
                SourceKind::Dir
            } else if file_type.is_file() {
                SourceKind::File
            } else {
                SourceKind::Other
            })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(SourceKind::Missing),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

fn validate_rel(rel: &str) -> Result<(), String> {
    if rel.is_empty() {
        return Err("empty output path".into());
    }
    for part in rel.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains('\\')
            || part.contains('\0')
        {
            return Err(format!("invalid output path {rel:?}"));
        }
    }
    Ok(())
}

fn private_dir_all(root: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_rel(rel)?;
    let mut current = root.to_path_buf();
    for part in rel.split('/') {
        current.push(part);
        match fs::DirBuilder::new().mode(0o700).create(&current) {
            Ok(()) => {
                fs::set_permissions(&current, fs::Permissions::from_mode(0o700))
                    .map_err(|error| format!("chmod {}: {error}", current.display()))?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(&current)
                    .map_err(|error| format!("inspect {}: {error}", current.display()))?;
                if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
                    return Err(format!("output path conflict at {}", current.display()));
                }
            }
            Err(error) => {
                return Err(format!("create directory {}: {error}", current.display()));
            }
        }
    }
    Ok(current)
}

pub(super) fn write_private(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    validate_rel(rel)?;
    let (dir, file_name) = match rel.rsplit_once('/') {
        Some((dir_rel, file_name)) => (private_dir_all(root, dir_rel)?, file_name),
        None => (root.to_path_buf(), rel),
    };
    let path = dir.join(file_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let mut file = options
        .open(&path)
        .map_err(|error| format!("create {}: {error}", path.display()))?;
    file.write_all(bytes)
        .map_err(|error| format!("write {}: {error}", path.display()))?;
    file.sync_all()
        .map_err(|error| format!("sync {}: {error}", path.display()))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("chmod {}: {error}", path.display()))?;
    Ok(())
}

pub(super) fn prepare_output(source: &Path, output: &Path) -> Result<(), String> {
    if output.as_os_str().is_empty() {
        return Err("output path is empty".into());
    }
    match fs::symlink_metadata(output) {
        Ok(_) => {
            return Err(format!(
                "output {} already exists; refusing to overwrite",
                output.display()
            ));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "cannot inspect output {}: {error}",
                output.display()
            ))
        }
    }
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or("output needs an existing parent directory")?;
    let parent_metadata = fs::metadata(parent)
        .map_err(|error| format!("output parent {}: {error}", parent.display()))?;
    if !parent_metadata.is_dir() {
        return Err(format!(
            "output parent {} is not a directory",
            parent.display()
        ));
    }
    let source_canonical =
        fs::canonicalize(source).map_err(|error| format!("canonicalize source: {error}"))?;
    let parent_canonical =
        fs::canonicalize(parent).map_err(|error| format!("canonicalize output parent: {error}"))?;
    let file_name = output
        .file_name()
        .ok_or("output must end with a directory name")?;
    if parent_canonical
        .join(file_name)
        .starts_with(&source_canonical)
    {
        return Err("output must be outside the source copy directory".into());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(output)
        .map_err(|error| format!("create output dir {}: {error}", output.display()))?;
    fs::set_permissions(output, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("chmod output dir: {error}"))?;
    Ok(())
}
