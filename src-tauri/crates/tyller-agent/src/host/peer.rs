//! The peer-uid check: who may talk to the host is decided here and
//! nowhere else. Linux `SO_PEERCRED`, macOS `LOCAL_PEERCRED`. A peer whose
//! uid is not the host's own uid is refused (logged by the caller, never
//! answered) -- the socket in a 0700 directory is the first wall, this is
//! the second.

use std::io;
use std::os::unix::io::AsRawFd;

/// The uid of the peer on the other end of `stream`.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &dyn AsRawFd) -> io::Result<u32> {
    // SAFETY: `ucred` is plain data; SO_PEERCRED fills it from the kernel
    // for a connected socket. The fd outlives the call.
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        );
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
}

#[cfg(target_os = "macos")]
pub fn peer_uid(stream: &dyn AsRawFd) -> io::Result<u32> {
    // SAFETY: `xucred` is plain data; LOCAL_PEERCRED fills it from the kernel.
    unsafe {
        let mut cred: libc::xucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::xucred>() as libc::socklen_t;
        let rc = libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        );
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.cr_uid)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn peer_uid(_stream: &dyn AsRawFd) -> io::Result<u32> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "peer credentials are not available on this platform",
    ))
}

/// Whether `uid` is the host's own uid. Root is not a shortcut: the host
/// serves its own user's terminals only (a root-owned host accepts root
/// peers, which is itself).
pub fn is_own_peer(uid: u32, own: u32) -> bool {
    uid == own
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    #[test]
    fn a_socketpair_peer_is_the_same_user() {
        let (a, _b) = UnixStream::pair().unwrap();
        let uid = peer_uid(&a).unwrap();
        assert_eq!(uid, super::super::current_uid());
        assert!(is_own_peer(uid, super::super::current_uid()));
    }
    #[test]
    fn another_uid_is_not_own_peer() {
        assert!(!is_own_peer(1001, 1000));
        assert!(!is_own_peer(0, 1000));
        assert!(is_own_peer(0, 0));
    }
}
