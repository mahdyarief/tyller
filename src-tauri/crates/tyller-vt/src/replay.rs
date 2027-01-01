//! A terminal written back as VT output, for a viewer that starts empty.

use std::ptr;

use tyller_vt_sys as sys;

use crate::{Error, Terminal, check, read_buffer};

/// Longest unfinished sequence a frozen terminal can carry.
pub(crate) const CONTINUATION_BYTES: usize = 64 * 1024;

/// A terminal's whole state at one moment, detached from the live terminal.
pub struct Frozen {
    state: Vec<u8>,
    /// The sequence or character the output stopped inside.
    pending: Vec<u8>,
}

struct Copy(sys::GhosttyTerminal);

impl Drop for Copy {
    fn drop(&mut self) {
        unsafe { sys::ghostty_terminal_free(self.0) };
    }
}

impl Terminal {
    /// Fails while an unfinished sequence is longer than [`CONTINUATION_BYTES`].
    pub fn freeze(&self) -> Result<Frozen, Error> {
        let pending = read_buffer(|buf, cap, written| unsafe {
            sys::ghostty_terminal_continuation_buf(self.raw(), buf, cap, written)
        })?;
        let (mut at, mut len) = (ptr::null_mut(), 0usize);
        let state = unsafe {
            check(sys::ghostty_snapshot_encode_alloc(
                self.raw(),
                ptr::null(),
                &mut at,
                &mut len,
            ))?;
            let state = std::slice::from_raw_parts(at, len).to_vec();
            sys::ghostty_free(ptr::null(), at, len);
            state
        };
        Ok(Frozen { state, pending })
    }
}

impl Frozen {
    /// Output that gives an empty terminal of the same grid this state: the
    /// scrollback, both screens, the modes and the unfinished sequence.
    pub fn replay(&self) -> Result<Vec<u8>, Error> {
        let copy = self.thaw()?;
        let mut screen = sys::GHOSTTY_TERMINAL_SCREEN_PRIMARY;
        unsafe {
            check(sys::ghostty_terminal_get(
                copy.0,
                sys::GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN,
                ptr::from_mut(&mut screen).cast(),
            ))?;
        }
        // The palette belongs to the viewer's theme.
        let all = sys::GHOSTTY_FORMATTER_EXTRAS_ALL & !sys::GHOSTTY_FORMATTER_EXTRA_PALETTE;
        let mut out;
        if screen == sys::GHOSTTY_TERMINAL_SCREEN_ALTERNATE {
            let mut program = copy.format(all, false)?;
            crate::render::append_replay_images(copy.0, &mut program);
            // The formatter only knows the screen in use: leave the program's
            // on the copy, as the program will do.
            let mode = [1049u16, 1047, 47]
                .into_iter()
                .find(|mode| copy.mode(*mode))
                .unwrap_or(1049);
            copy.write(format!("\x1b[?{mode}l").as_bytes());
            let shell = !(sys::GHOSTTY_FORMATTER_EXTRA_MODES
                | sys::GHOSTTY_FORMATTER_EXTRA_SCROLLING_REGION
                | sys::GHOSTTY_FORMATTER_EXTRA_KEYBOARD);
            out = copy.format(all & shell, true)?;
            crate::render::append_replay_images(copy.0, &mut out);
            // Entered here, before the program's own modes, with a plain pen.
            out.extend_from_slice(format!("\x1b[?{mode}h\x1b[0m").as_bytes());
            out.extend_from_slice(&program);
        } else {
            out = copy.format(all, true)?;
            crate::render::append_replay_images(copy.0, &mut out);
        }
        out.extend_from_slice(&self.pending);
        Ok(out)
    }

    fn thaw(&self) -> Result<Copy, Error> {
        let (mut decoder, mut terminal) = (ptr::null_mut(), ptr::null_mut());
        unsafe {
            check(sys::ghostty_snapshot_decoder_new_buf(
                ptr::null(),
                &mut decoder,
                self.state.as_ptr(),
                self.state.len(),
            ))?;
            let result = check(sys::ghostty_snapshot_decoder_decode(decoder, &mut terminal));
            sys::ghostty_snapshot_decoder_free(decoder);
            result?;
        }
        Ok(Copy(terminal))
    }
}

impl Copy {
    fn write(&self, bytes: &[u8]) {
        unsafe { sys::ghostty_terminal_vt_write(self.0, bytes.as_ptr(), bytes.len()) };
    }

    fn mode(&self, mode: u16) -> bool {
        let mut mode = sys::GhosttyTerminalModeConfig { mode, value: false };
        let result = unsafe {
            sys::ghostty_terminal_get(
                self.0,
                sys::GHOSTTY_TERMINAL_DATA_MODE,
                ptr::from_mut(&mut mode).cast(),
            )
        };
        result == sys::GHOSTTY_SUCCESS && mode.value
    }

    fn format(&self, extras: u32, unwrap: bool) -> Result<Vec<u8>, Error> {
        let emit = sys::GHOSTTY_FORMATTER_FORMAT_VT;
        // Untrimmed: the rows below the last text keep the cursor in place.
        let trim = false;
        let mut formatter = ptr::null_mut();
        let (mut at, mut len) = (ptr::null_mut(), 0usize);
        unsafe {
            check(sys::ghostty_formatter_terminal_new(
                ptr::null(),
                &mut formatter,
                self.0,
            ))?;
            let result = (|| {
                for (option, value) in [
                    (sys::GHOSTTY_FORMATTER_OPT_EMIT, ptr::from_ref(&emit).cast()),
                    (sys::GHOSTTY_FORMATTER_OPT_TRIM, ptr::from_ref(&trim).cast()),
                    (
                        sys::GHOSTTY_FORMATTER_OPT_UNWRAP,
                        ptr::from_ref(&unwrap).cast(),
                    ),
                    (
                        sys::GHOSTTY_FORMATTER_OPT_EXTRAS,
                        ptr::from_ref(&extras).cast(),
                    ),
                ] {
                    check(sys::ghostty_formatter_set(formatter, option, value))?;
                }
                check(sys::ghostty_formatter_format_alloc(
                    formatter,
                    ptr::null(),
                    &mut at,
                    &mut len,
                ))?;
                if len == 0 {
                    return Ok(Vec::new());
                }
                let bytes = std::slice::from_raw_parts(at, len).to_vec();
                sys::ghostty_free(ptr::null(), at, len);
                Ok(bytes)
            })();
            sys::ghostty_formatter_free(formatter);
            result
        }
    }
}

#[cfg(test)]
#[path = "tests/replay.rs"]
mod tests;
