use super::*;

impl OutputQueue {
    #[cfg(feature = "native-vt")]
    pub fn enable_native(&self) {
        self.lock().native = Some(NativeOutput::default());
    }

    pub fn set_native_visible(&self, visible: bool, now: Instant) {
        let mut state = self.lock();
        if !self.is_closed() && state.native.as_ref().is_some_and(|n| n.visible != visible) {
            state.reset_native(visible, now);
            self.changed.notify_all();
        }
    }

    pub fn restart_native(&self, now: Instant) {
        let mut state = self.lock();
        if self.is_closed() {
            return;
        }
        if let Some(visible) = state.native.as_ref().map(|native| native.visible) {
            state.reset_native(visible, now);
        }
    }

    #[cfg(feature = "native-vt")]
    pub fn native_acknowledged(&self) -> u64 {
        self.lock()
            .native
            .as_ref()
            .expect("native output")
            .actual_ack
    }

    #[cfg(feature = "native-vt")]
    pub fn dirty_native(&self, at: Instant) {
        self.schedule_native(at, 0);
    }

    #[cfg(feature = "native-vt")]
    pub fn dirty_native_output(&self, at: Instant, bytes: usize) {
        self.schedule_native(at, bytes);
    }

    #[cfg(feature = "native-vt")]
    fn schedule_native(&self, at: Instant, bytes: usize) {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if !native.visible {
            return;
        }
        if native.dirty_at.is_none_or(|old| at < old) || (native.coalesce_bytes != 0 && bytes == 0)
        {
            native.dirty_at = Some(at);
            native.coalesce_bytes = bytes;
        } else if native.coalesce_bytes != 0 {
            let was_due = native.coalesce_bytes >= IMMEDIATE_BYTES;
            native.coalesce_bytes = native.coalesce_bytes.saturating_add(bytes);
            if was_due || native.coalesce_bytes < IMMEDIATE_BYTES {
                return;
            }
        } else {
            return;
        }
        drop(state);
        self.poke();
    }

    #[cfg(feature = "native-vt")]
    pub fn defer_native(&self, at: Instant) {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if native.visible {
            native.dirty_at = Some(at);
            native.coalesce_bytes = 0;
            native.signaled = false;
        }
        drop(state);
        self.poke();
    }

    #[cfg(feature = "native-vt")]
    pub fn fail_native(&self) {
        let mut state = self.lock();
        state.reset_native(false, Instant::now());
        state.failure = Some("Native terminal failed");
        self.closed.store(true, Ordering::Release);
        drop(state);
        self.changed.notify_all();
        self.poke();
    }

    pub fn native_control(
        &self,
        now: Instant,
        class: PresentationClass,
        mut push: impl FnMut(NativeControl) -> bool,
    ) -> Option<Instant> {
        let mut state = self.lock();
        let pending = state.pending.len();
        let last_sent_at = state.last_sent_at;
        let native = state.native.as_mut()?;
        if self.is_closed() || !native.visible {
            return None;
        }
        if let Some(offset) = native.reset {
            if !push(NativeControl::Reset(offset)) {
                return Some(now);
            }
            native.reset = None;
        }
        let mut due = native.dirty_at?;
        if native.coalesce_bytes != 0 {
            let gap = last_sent_at.map(|sent| due.saturating_duration_since(sent));
            due += coalesce_delay(class.into(), gap, native.coalesce_bytes);
        }
        if native.signaled || pending != 0 {
            return None;
        }
        if due <= now && push(NativeControl::Dirty) {
            native.signaled = true;
            None
        } else {
            Some(due)
        }
    }

    #[cfg(feature = "native-vt")]
    pub fn begin_native_capture(&self, refresh: bool, now: Instant) -> Option<NativeCapture> {
        let mut state = self.lock();
        if self.is_closed() || !state.native.as_ref()?.visible {
            return None;
        }
        if refresh {
            state.reset_native(true, now);
        }
        let pending = state.pending.len();
        let native = state.native.as_mut()?;
        if pending != 0 || native.dirty_at.is_none_or(|due| due > now) {
            native.signaled = false;
            drop(state);
            self.poke();
            return None;
        }
        // A concurrent poll can deliver the reset while this frame is being
        // encoded. The capture already services its dirty notification.
        native.signaled = true;
        Some(NativeCapture {
            generation: native.generation,
            full: native.full,
        })
    }

    #[cfg(feature = "native-vt")]
    pub fn take_native_buffer(&self, capture: &NativeCapture) -> Vec<u8> {
        let mut state = self.lock();
        if state.pending.is_empty()
            && state
                .native
                .as_ref()
                .is_some_and(|native| native.generation == capture.generation)
        {
            return std::mem::take(&mut state.pending).into();
        }
        Vec::new()
    }

    #[cfg(feature = "native-vt")]
    pub fn commit_native(
        &self,
        capture: NativeCapture,
        bytes: Vec<u8>,
        now: Instant,
    ) -> Option<u64> {
        let mut state = self.lock();
        let native = state.native.as_mut().expect("native output");
        if self.is_closed() || native.generation != capture.generation {
            return None;
        }
        native.dirty_at = None;
        native.coalesce_bytes = 0;
        native.signaled = false;
        native.full = false;
        let end = state.credit.sent_bytes() + bytes.len() as u64;
        // Presentation frames are delivery payloads, never replay content: web
        // viewers consume the replay log as raw PTY output.
        if !bytes.is_empty() {
            state.pending = bytes.into();
            state.pending_since = Some(now);
        }
        drop(state);
        self.poke();
        Some(end)
    }
}
