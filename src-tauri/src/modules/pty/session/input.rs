use super::*;
use std::io::Write;
#[cfg(feature = "native-vt")]
use std::{
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

pub(super) const MAX_WRITE_BYTES: usize = 64 * 1024;

pub(super) struct InputMessage {
    pub(super) payload: InputPayload,
    pub(super) cancel: Option<watch::Receiver<bool>>,
    /// Receives the write result; absent for fire-and-forget terminal replies.
    pub(super) done: Option<oneshot::Sender<Result<(), String>>>,
}

pub(super) enum InputPayload {
    Bytes(Vec<u8>),
    #[cfg(feature = "native-vt")]
    Native(super::super::native_input::NativeInput),
    /// Tyller's own paste: the writer refuses it while mode 2004 is off.
    #[cfg(feature = "native-vt")]
    OwnPaste(String),
}

impl InputMessage {
    pub(super) fn deliver(
        self,
        writer: &mut impl Write,
        #[cfg(feature = "native-vt")] native: Option<&NativePane>,
    ) {
        let abandoned = self.done.as_ref().is_some_and(|done| done.is_closed());
        let cancelled = self.cancel.as_ref().is_some_and(|cancel| *cancel.borrow());
        let result = if abandoned {
            Err("abandoned".into())
        } else if cancelled {
            Err("turn cancelled".into())
        } else {
            let bytes = match self.payload {
                InputPayload::Bytes(bytes) => Ok(bytes),
                #[cfg(feature = "native-vt")]
                InputPayload::Native(input) => native
                    .ok_or_else(|| "PTY uses the webview terminal".to_string())
                    .and_then(|native| {
                        native.run("encode input", |model| {
                            super::super::native_input::encode(input, &mut model.terminal)
                        })
                    }),
                #[cfg(feature = "native-vt")]
                InputPayload::OwnPaste(text) => native
                    .ok_or_else(|| "PTY uses the webview terminal".to_string())
                    .and_then(|native| {
                        native.run("encode input", |model| {
                            super::super::native_input::encode_own(
                                super::super::native_input::NativeInput::Paste { text },
                                &mut model.terminal,
                            )
                        })
                    }),
            };
            bytes.and_then(|bytes| {
                for chunk in bytes.chunks(MAX_WRITE_BYTES) {
                    writer.write_all(chunk).map_err(|e| {
                        log::debug!("pty write failed: {e}");
                        e.to_string()
                    })?;
                }
                Ok(())
            })
        };
        if let Some(done) = self.done {
            let _ = done.send(result);
        }
    }
}

impl Session {
    /// Queues `bytes` for the writer thread and resolves with the result of
    /// the actual pipe write, so callers still see real I/O errors in order.
    pub(crate) async fn write(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.queue_write(bytes, None).await
    }

    #[cfg(feature = "native-vt")]
    pub(in crate::modules::pty) async fn write_native(
        &self,
        input: super::super::native_input::NativeInput,
    ) -> Result<(), String> {
        if self.native.is_none() {
            return Err("PTY uses the webview terminal".into());
        }
        self.enqueue(InputPayload::Native(input), None).await
    }

    #[cfg(feature = "native-vt")]
    pub(in crate::modules::pty) fn typed(&self) -> bool {
        *self.touched.borrow()
    }

    /// Only the next key of a person counts from here.
    #[cfg(feature = "native-vt")]
    pub(in crate::modules::pty) fn forget_typed(&self) {
        self.touched.send_replace(false);
    }

    #[cfg(feature = "native-vt")]
    pub(in crate::modules::pty) fn queue_native_blocking(
        &self,
        input: super::super::native_input::NativeInput,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        self.queue_native_waiting(InputPayload::Native(input), still, limit)
    }

    /// Queues Tyller's own paste and waits for the write result. The writer
    /// refuses it when mode 2004 is off at that moment.
    #[cfg(feature = "native-vt")]
    pub(in crate::modules::pty) fn queue_own_paste_blocking(
        &self,
        text: String,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        self.queue_native_waiting(InputPayload::OwnPaste(text), still, limit)
    }

    /// Waits for the actual write result, so a dropped Enter is not "sent".
    /// Gives up after `limit`, still asking `still`, and drops the receiver so
    /// the writer skips the input if nobody waits for it any more.
    #[cfg(feature = "native-vt")]
    fn queue_native_waiting(
        &self,
        payload: InputPayload,
        still: impl Fn() -> bool,
        limit: Duration,
    ) -> NativeWait {
        const STEP: Duration = Duration::from_millis(10);
        if self.typed() {
            return NativeWait::Typed;
        }
        let started = Instant::now();
        let (done, result) = oneshot::channel();
        let mut message = InputMessage {
            payload,
            cancel: Some(self.touched.subscribe()),
            done: Some(done),
        };
        loop {
            if !still() {
                return NativeWait::Stopped;
            }
            if self.typed() {
                return NativeWait::Typed;
            }
            if started.elapsed() >= limit {
                return NativeWait::TimedOut;
            }
            match self.input.try_send(message) {
                Ok(()) => break,
                Err(mpsc::error::TrySendError::Closed(_)) => return NativeWait::Failed,
                Err(mpsc::error::TrySendError::Full(back)) => {
                    message = back;
                    thread::sleep(STEP);
                }
            }
        }
        let mut result = result;
        loop {
            match result.try_recv() {
                Ok(Ok(())) => return NativeWait::Written,
                Ok(Err(_)) => return NativeWait::Failed,
                Err(oneshot::error::TryRecvError::Closed) => return NativeWait::Failed,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
            if !still() {
                return NativeWait::Stopped;
            }
            if self.typed() {
                return NativeWait::Typed;
            }
            if started.elapsed() >= limit {
                return NativeWait::TimedOut;
            }
            thread::sleep(STEP);
        }
    }

    pub(in crate::modules::pty) async fn queue_write(
        &self,
        bytes: Vec<u8>,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<(), String> {
        self.enqueue(InputPayload::Bytes(bytes), cancel).await
    }

    async fn enqueue(
        &self,
        payload: InputPayload,
        mut cancel: Option<watch::Receiver<bool>>,
    ) -> Result<(), String> {
        if cancel.is_none() && !is_focus_report(&payload) && !is_wheel_report(&payload) {
            self.touched.send_replace(true);
        }
        if cancel.is_none() && person_typed(&payload) {
            use std::sync::atomic::Ordering::Relaxed;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            self.typed_at.store(now, Relaxed);
            let (text, enter) = entered(&payload);
            let line = self.line.fetch_add(text, Relaxed) + text;
            if enter {
                self.line.store(0, Relaxed);
                self.submitted.send_replace((now, line));
            }
        }
        let reserve = self.input.reserve();
        let permit = if let Some(token) = &mut cancel {
            tokio::select! {
                biased;
                Ok(_) = token.wait_for(|value| *value) => return Err("turn cancelled".into()),
                permit = reserve => permit,
            }
        } else {
            reserve.await
        }
        .map_err(|_| "PTY input is closed".to_string())?;
        let (done, result) = oneshot::channel();
        permit.send(InputMessage {
            payload,
            cancel,
            done: Some(done),
        });
        result
            .await
            .map_err(|_| "PTY input is closed".to_string())?
    }
}

fn is_focus_report(payload: &InputPayload) -> bool {
    match payload {
        InputPayload::Bytes(bytes) => {
            bytes.as_slice() == b"\x1b[I" || bytes.as_slice() == b"\x1b[O"
        }
        #[cfg(feature = "native-vt")]
        InputPayload::Native(super::super::native_input::NativeInput::Focus { .. }) => true,
        #[cfg(feature = "native-vt")]
        InputPayload::Native(_) | InputPayload::OwnPaste(_) => false,
    }
}

/// Input that can leave text in the terminal. Clicks, scrolling, focus and what
/// the terminal answers by itself cannot.
fn person_typed(payload: &InputPayload) -> bool {
    match payload {
        InputPayload::Bytes(bytes) => !only_reports(bytes),
        #[cfg(feature = "native-vt")]
        InputPayload::Native(input) => {
            use super::super::native_input::NativeInput as Input;
            !matches!(
                input,
                Input::Focus { .. } | Input::Mouse { .. } | Input::Arrows { .. }
            )
        }
        // Tyller's own paste.
        #[cfg(feature = "native-vt")]
        InputPayload::OwnPaste(_) => false,
    }
}

/// How much text the input holds, and whether it ends with Enter.
pub(super) fn entered(payload: &InputPayload) -> (usize, bool) {
    match payload {
        InputPayload::Bytes(bytes) => {
            let enter = bytes.ends_with(b"\r") && !bytes.ends_with(b"\x1b\r")
                || matches!(
                    bytes.as_slice(),
                    b"\x1b[13u" | b"\x1b[13;1u" | b"\x1b[13;1:1u"
                );
            let keys = bytes.starts_with(b"\x1b") && !bytes.starts_with(b"\x1b[200~");
            (if keys { 0 } else { bytes.len() }, enter)
        }
        #[cfg(feature = "native-vt")]
        InputPayload::Native(input) => {
            use super::super::native_input::NativeInput as Input;
            match input {
                Input::Paste { text } => (text.len(), false),
                Input::Submit { text } => (text.len(), true),
                // Enter and keypad Enter, pressed without Shift, Ctrl, Alt or Super.
                Input::Key {
                    key: 58 | 97,
                    action: 1,
                    mods,
                    ..
                } => (0, mods & 15 == 0),
                Input::Key {
                    action: 1 | 2,
                    utf8,
                    ..
                } => (utf8.as_ref().map_or(0, String::len), false),
                _ => (0, false),
            }
        }
        #[cfg(feature = "native-vt")]
        InputPayload::OwnPaste(_) => (0, false),
    }
}

/// Only mouse and focus reports, answers to queries, and the plain up and down
/// arrows that a scroll turns into in a full-screen program.
pub(super) fn only_reports(mut rest: &[u8]) -> bool {
    while !rest.is_empty() {
        // An old mouse report has three bytes after its head.
        if rest.starts_with(b"\x1b[M") && rest.len() >= 6 {
            rest = &rest[6..];
            continue;
        }
        let len = if let Some(body) = rest.strip_prefix(b"\x1b[") {
            let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                return false;
            };
            // No key sends a private mark.
            let private = matches!(body.first(), Some(b'?' | b'<' | b'>' | b'='));
            let answer = matches!(body[end], b'R' | b'c' | b'n' | b't' | b'M')
                && body.first().is_some_and(u8::is_ascii_digit);
            let bare = end == 0 && matches!(body[0], b'I' | b'O' | b'A' | b'B');
            if !(private || answer || bare) {
                return false;
            }
            2 + end + 1
        } else if rest.starts_with(b"\x1bOA") || rest.starts_with(b"\x1bOB") {
            3
        } else if rest.starts_with(b"\x1b]") || rest.starts_with(b"\x1bP") {
            let bell = rest.iter().position(|b| *b == 7).map(|at| at + 1);
            let end = rest[2..]
                .windows(2)
                .position(|w| w == b"\x1b\\")
                .map(|at| at + 4);
            match [bell, end].into_iter().flatten().min() {
                Some(len) => len,
                None => return false,
            }
        } else {
            return false;
        };
        rest = &rest[len..];
    }
    true
}

/// Only complete wheel reports: a person who scrolls has typed nothing.
fn is_wheel_report(payload: &InputPayload) -> bool {
    matches!(payload, InputPayload::Bytes(bytes) if only_wheel_reports(bytes))
}

pub(super) fn only_wheel_reports(mut rest: &[u8]) -> bool {
    // 64 is up and 65 is down; 4, 8 and 16 are Shift, Alt and Ctrl.
    let wheel = |button: u32| matches!(button & !28, 64 | 65);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        if let Some(sgr) = rest.strip_prefix(b"\x1b[<") {
            let Some(end) = sgr.iter().position(|b| !b.is_ascii_digit() && *b != b';') else {
                return false;
            };
            let numbers: Option<Vec<u32>> = std::str::from_utf8(&sgr[..end])
                .ok()
                .and_then(|text| text.split(';').map(|n| n.parse().ok()).collect());
            if sgr[end] != b'M' || !matches!(numbers.as_deref(), Some([b, _, _]) if wheel(*b)) {
                return false;
            }
            rest = &sgr[end + 1..];
        } else if let Some([button, col, row, tail @ ..]) = rest.strip_prefix(b"\x1b[M") {
            if *button < 32 || !wheel(u32::from(*button) - 32) || *col < 33 || *row < 33 {
                return false;
            }
            rest = tail;
        } else {
            return false;
        }
    }
    true
}

/// Only generated replies expire when shell integration announces a new
/// prompt. The writer checks cancellation after earlier writes unblock.
pub(super) struct Replies {
    input: mpsc::Sender<InputMessage>,
    pending: Mutex<watch::Sender<bool>>,
}

impl Replies {
    pub(super) fn new(input: mpsc::Sender<InputMessage>) -> Self {
        Self {
            input,
            pending: Mutex::new(watch::channel(false).0),
        }
    }

    pub(super) fn prompt(&self) {
        let mut pending = self.pending.lock().unwrap();
        if pending.receiver_count() != 0 {
            pending.send_replace(true);
            *pending = watch::channel(false).0;
        }
    }

    pub(super) fn queue(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let cancel = self.pending.lock().unwrap().subscribe();
        if self
            .input
            .try_send(InputMessage {
                payload: InputPayload::Bytes(bytes),
                cancel: Some(cancel),
                done: None,
            })
            .is_err()
        {
            log::debug!("pty terminal reply dropped: input queue is full");
        }
    }
}

pub(super) fn type_resume(input: &mpsc::Sender<InputMessage>, resume: ResumeLine) {
    let mut bytes = resume.line.into_bytes();
    bytes.push(b'\n');
    let sent = input
        .try_send(InputMessage {
            payload: InputPayload::Bytes(bytes),
            cancel: None,
            done: None,
        })
        .is_ok();
    if !sent {
        log::debug!("resume line dropped: input queue is full");
    }
    forget_after_send(sent, &*resume.written);
}
