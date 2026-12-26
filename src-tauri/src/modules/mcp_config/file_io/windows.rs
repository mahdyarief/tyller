use super::*;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
};

pub(super) fn directory(path: &Path, create: bool, private: bool) -> Result<Vec<File>, String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(IO.into());
    }
    let mut handles = Vec::new();
    let mut secure = false;
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !part.has_root() {
            continue;
        }
        secure |= private && part.file_name().is_some_and(|name| name == "mcp-backups");
        let open = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(part)
        };
        let file = match open() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                std::fs::create_dir(part).map_err(|_| IO)?;
                let file = std::fs::OpenOptions::new()
                    .access_mode(0x00060000)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(part)
                    .map_err(|_| LINK)?;
                if secure || private && part == path {
                    owner_only(&file, true)?;
                }
                file
            }
            result => result.map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "missing directory"
                } else {
                    LINK
                }
            })?,
        };
        let meta = file.metadata().map_err(|_| IO)?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(LINK.into());
        }
        if secure || private && part == path {
            owner_only(&file, false)?;
        }
        handles.push(file);
    }
    Ok(handles)
}

struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::LocalFree(self.0);
        }
    }
}

fn owner_only(file: &File, apply: bool) -> Result<(), String> {
    let error = "MCP backups require owner-only permissions";
    let mut descriptor = Descriptor(null_mut());
    let mut owner = null_mut();
    let mut acl = null_mut();
    let handle = file.as_raw_handle();
    unsafe {
        if GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor.0,
        ) != 0
            || owner.is_null()
        {
            return Err(error.into());
        }
        if apply {
            let mut buffer = [0u32; 64];
            let acl = buffer.as_mut_ptr().cast::<ACL>();
            if InitializeAcl(acl, 256, ACL_REVISION) == 0
                || AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, owner) == 0
                || SetSecurityInfo(
                    handle,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    acl,
                    null(),
                ) != 0
            {
                return Err(error.into());
            }
            return Ok(());
        }
        let mut ace = null_mut();
        if acl.is_null() || (*acl).AceCount != 1 || GetAce(acl, 0, &mut ace) == 0 {
            return Err(error.into());
        }
        let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
        if ace.Header.AceType != 0
            || EqualSid(owner, (&ace.SidStart as *const u32).cast_mut().cast()) == 0
        {
            return Err(error.into());
        }
    }
    Ok(())
}

fn identity(file: &File) -> Result<(u32, u32, u32), String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
    {
        return Err(LINK.into());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn target(path: &Path, private: bool) -> Result<Option<File>, String> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(LINK.into()),
    };
    let meta = file.metadata().map_err(|_| IO)?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(LINK.into());
    }
    identity(&file)?;
    if private {
        owner_only(&file, false)?;
    }
    Ok(Some(file))
}

pub(in super::super) fn read_bytes(path: &Path, file: &str) -> Result<Option<Vec<u8>>, String> {
    read_mode(path, file, false)
}
pub(super) fn read_mode(path: &Path, file: &str, private: bool) -> Result<Option<Vec<u8>>, String> {
    let _dirs = match directory(path.parent().ok_or(IO)?, false, private) {
        Err(e) if e == "missing directory" => return Ok(None),
        result => result?,
    };
    let Some(opened) = target(path, private)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    opened
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("{file} exceeds the {MAX_BYTES} byte limit"));
    }
    Ok(Some(bytes))
}

pub(in super::super) struct Stage {
    _dirs: Vec<File>,
    path: PathBuf,
    tmp: tempfile::NamedTempFile,
    original: Option<(u32, u32, u32)>,
    private: bool,
}
impl Stage {
    pub(in super::super) fn publish(self) -> Result<(), String> {
        let current = target(&self.path, self.private)?
            .as_ref()
            .map(identity)
            .transpose()?;
        if current != self.original {
            return Err(STALE.into());
        }
        self.tmp.persist(self.path).map_err(|_| IO)?;
        Ok(())
    }
}

pub(in super::super) fn stage(path: &Path, bytes: &[u8], private: bool) -> Result<Stage, String> {
    let parent = path.parent().ok_or(IO)?;
    let dirs = directory(parent, true, private)?;
    let existing = target(path, private)?;
    if let Some(file) = &existing {
        if file.metadata().map_err(|_| IO)?.permissions().readonly() {
            return Err("MCP file is read-only.".into());
        }
    }
    let original = existing.as_ref().map(identity).transpose()?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|_| IO)?;
    if private {
        let acl = std::fs::OpenOptions::new()
            .access_mode(0x00060000)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(tmp.path())
            .map_err(|_| IO)?;
        if identity(&acl)? != identity(tmp.as_file())? {
            return Err(STALE.into());
        }
        owner_only(&acl, true)?;
    }
    tmp.write_all(bytes).map_err(|_| IO)?;
    tmp.as_file().sync_all().map_err(|_| IO)?;
    Ok(Stage {
        _dirs: dirs,
        path: path.into(),
        tmp,
        original,
        private,
    })
}
