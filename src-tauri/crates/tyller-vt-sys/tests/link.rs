use std::{ffi::CStr, ptr};

use tyller_vt_sys::{
    GHOSTTY_SUCCESS, GHOSTTY_VT_VERSION, ghostty_terminal_free, ghostty_terminal_new,
    ghostty_terminal_resize, ghostty_terminal_vt_write, ghostty_version,
};

#[test]
fn links_pinned_terminal_library() {
    unsafe {
        let version = ghostty_version();
        assert!(!version.is_null());
        assert_eq!(
            CStr::from_ptr(version).to_bytes_with_nul(),
            GHOSTTY_VT_VERSION
        );

        let mut terminal = ptr::null_mut();
        assert_eq!(
            ghostty_terminal_new(ptr::null(), &mut terminal, 80, 24),
            GHOSTTY_SUCCESS
        );
        assert!(!terminal.is_null());
        let bytes = b"hello\x1b[31m world\r\n";
        ghostty_terminal_vt_write(terminal, bytes.as_ptr(), bytes.len());
        ghostty_terminal_free(terminal);
    }
}

#[test]
fn repeated_create_write_resize_free_cycles() {
    unsafe {
        for _ in 0..16 {
            let mut terminal = ptr::null_mut();
            assert_eq!(
                ghostty_terminal_new(ptr::null(), &mut terminal, 80, 24),
                GHOSTTY_SUCCESS
            );
            assert!(!terminal.is_null());
            let bytes = b"cycle\x1b[31m text\r\n";
            ghostty_terminal_vt_write(terminal, bytes.as_ptr(), bytes.len());
            assert_eq!(
                ghostty_terminal_resize(terminal, 40, 10, 0, 0),
                GHOSTTY_SUCCESS
            );
            let more = b"after resize";
            ghostty_terminal_vt_write(terminal, more.as_ptr(), more.len());
            assert_eq!(
                ghostty_terminal_resize(terminal, 80, 24, 0, 0),
                GHOSTTY_SUCCESS
            );
            ghostty_terminal_free(terminal);
        }
    }
}
