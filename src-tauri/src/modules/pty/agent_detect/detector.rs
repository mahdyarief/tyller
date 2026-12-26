use super::*;

struct NotificationLimiter {
    window_start: Option<Instant>,
    count: u8,
    last: Option<(Instant, TerminalNotification)>,
}

impl NotificationLimiter {
    fn new() -> Self {
        Self {
            window_start: None,
            count: 0,
            last: None,
        }
    }

    fn allow(&mut self, now: Instant, notification: &TerminalNotification) -> bool {
        if let Some((at, previous)) = &self.last {
            if previous == notification && now.saturating_duration_since(*at) < NOTIFY_DUPLICATE {
                return false;
            }
        }
        let fresh = self
            .window_start
            .is_none_or(|start| now.saturating_duration_since(start) >= NOTIFY_WINDOW);
        if fresh {
            self.window_start = Some(now);
            self.count = 0;
        }
        if self.count >= NOTIFY_BURST {
            return false;
        }
        self.count += 1;
        self.last = Some((now, notification.clone()));
        true
    }
}

#[derive(Default)]
struct KittyPending {
    id: Option<String>,
    title: String,
    body: String,
}

pub struct AgentDetector {
    state: State,
    osc: Vec<u8>,
    pub(super) link: Arc<AgentLink>,
    status: Status,
    /// When generic attention was last emitted; consulted only while armed.
    last_attention: Option<Instant>,
    limiter: NotificationLimiter,
    kitty: KittyPending,
    clock: fn() -> Instant,
    /// A command runs or is being typed: its output may not move the pane.
    in_command: bool,
    /// The only host name OSC 7 may carry; `None` accepts any (SSH, WSL).
    local_host: Option<String>,
}

impl AgentDetector {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_link(AgentLink::new())
    }

    pub fn with_link(link: Arc<AgentLink>) -> Self {
        Self::with_clock(link, Instant::now)
    }

    pub(super) fn with_clock(link: Arc<AgentLink>, clock: fn() -> Instant) -> Self {
        Self {
            state: State::Ground,
            osc: Vec::new(),
            link,
            status: Status::Working,
            last_attention: None,
            limiter: NotificationLimiter::new(),
            kitty: KittyPending::default(),
            clock,
            in_command: false,
            local_host: None,
        }
    }

    pub fn with_local_host(mut self, host: Option<String>) -> Self {
        self.local_host = host;
        self
    }

    /// Feed a chunk of raw PTY output. Agent transitions come only from OSC
    /// sequences (`133` prompt boundaries, hook markers, notifications), never
    /// from raw output, so a TUI agent that repaints continuously never flaps
    /// working/waiting. A bare BEL is reported as a terminal notification.
    pub fn process<F: FnMut(Signal)>(&mut self, input: &[u8], mut emit: F) {
        let mut i = 0;
        while i < input.len() {
            match self.state {
                State::Ground => {
                    // Output without an escape or bell is never interesting.
                    let Some(at) = memchr2(ESC, BEL, &input[i..]) else {
                        return;
                    };
                    i += at + 1;
                    if input[i - 1] == BEL {
                        self.bell(&mut emit);
                    } else {
                        self.state = State::Esc;
                    }
                }
                State::Esc => {
                    let b = input[i];
                    i += 1;
                    match b {
                        OSC_INTRO => {
                            self.state = State::Osc;
                            self.osc.clear();
                        }
                        ESC => {}
                        _ => self.state = State::Ground,
                    }
                }
                State::Osc => {
                    // The body runs to BEL or ESC; copy it as one run.
                    let rest = &input[i..];
                    let end = memchr2(BEL, ESC, rest).unwrap_or(rest.len());
                    let room = OSC_MAX - self.osc.len();
                    if end > room {
                        // Oversized: drop it and resume plain scanning after
                        // the byte that overflowed.
                        self.osc.clear();
                        self.state = State::Ground;
                        i += room + 1;
                        continue;
                    }
                    self.osc.extend_from_slice(&rest[..end]);
                    i += end;
                    match rest.get(end) {
                        Some(&BEL) => {
                            i += 1;
                            self.finish_osc(&mut emit);
                            self.state = State::Ground;
                        }
                        Some(_) => {
                            i += 1;
                            self.state = State::OscEsc;
                        }
                        None => {}
                    }
                }
                State::OscEsc => {
                    let b = input[i];
                    i += 1;
                    match b {
                        ST_FINAL => {
                            self.finish_osc(&mut emit);
                            self.state = State::Ground;
                        }
                        ESC => {}
                        _ => {
                            self.osc.clear();
                            self.state = State::Ground;
                        }
                    }
                }
            }
        }
    }

    /// Called when the underlying PTY closes. Reports the agent as exited so the
    /// UI doesn't leave a stale entry if the shell died mid-command.
    pub fn finish<F: FnMut(Signal)>(&mut self, mut emit: F) {
        if self.disarm() {
            emit(Signal::Transition(Transition::Exited));
        }
    }

    fn disarm(&mut self) -> bool {
        self.status = Status::Working;
        self.last_attention = None;
        self.link.disarm()
    }

    fn note_attention(&mut self) {
        self.last_attention = Some((self.clock)());
    }

    fn finish_osc<F: FnMut(Signal)>(&mut self, emit: &mut F) {
        let body = std::mem::take(&mut self.osc);
        let (ps, pt) = match body.iter().position(|&c| c == b';') {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => (&body[..], &body[0..0]),
        };
        match ps {
            b"7" if !self.in_command => {
                if let Some(cwd) = osc7_cwd(pt, self.local_host.as_deref(), cfg!(windows)) {
                    emit(Signal::Cwd(cwd));
                }
            }
            b"133" => self.handle_osc133(pt, emit),
            // OSC 9;4 is taskbar progress and 9;<n>; are ConEmu commands.
            b"9" if !is_conemu_command(pt) => {
                let notification = notification(NotificationKind::Osc9, None, pt);
                self.generic_notification(notification, emit);
            }
            b"99" => {
                let notification = self.handle_osc99(pt);
                self.generic_notification(notification, emit);
            }
            b"777" => self.handle_osc777(pt, emit),
            _ => {}
        }
    }

    fn handle_osc777<F: FnMut(Signal)>(&mut self, pt: &[u8], emit: &mut F) {
        if let Some(tail) = pt.strip_prefix(TYLLER_MARKER) {
            // PTY output is untrusted: only self-arm for known agents.
            let (agent, event) = match tail.iter().position(|&c| c == b';') {
                Some(i) => {
                    let Ok(name) = std::str::from_utf8(&tail[..i]) else {
                        return;
                    };
                    if !registered_agents().iter().any(|a| a.id == name) {
                        return;
                    }
                    (name, &tail[i + 1..])
                }
                None => ("claude", tail),
            };
            if self.link.is_hooked() {
                return;
            }
            // Self-arms when no shell preexec fired (bash, Windows, tmux).
            match event {
                b"working" => {
                    self.ensure_armed(agent, emit);
                    self.set_working(emit);
                }
                b"attention" => {
                    self.ensure_armed(agent, emit);
                    self.status = Status::Waiting;
                    self.note_attention();
                    emit(Signal::Transition(Transition::Attention));
                }
                b"finished" => {
                    self.ensure_armed(agent, emit);
                    self.status = Status::Waiting;
                    self.note_attention();
                    emit(Signal::Transition(Transition::Finished));
                }
                _ => {}
            }
            return;
        }
        let notification = pt.strip_prefix(b"notify;").and_then(|rest| {
            let (title, body) = match rest.iter().position(|&c| c == b';') {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => (&rest[0..0], rest),
            };
            notification(NotificationKind::Osc777, Some(title), body)
        });
        self.generic_notification(notification, emit);
    }

    fn handle_osc133<F: FnMut(Signal)>(&mut self, pt: &[u8], emit: &mut F) {
        match pt.first() {
            Some(b'A' | b'D') => self.in_command = false,
            Some(b'B' | b'C') => self.in_command = true,
            _ => {}
        }
        let command = match pt.first() {
            Some(b'A' | b'C' | b'D') => self.link.next_command(),
            _ => 0,
        };
        match pt.first() {
            Some(b'A') => emit(Signal::Prompt),
            Some(b'C') => {
                if self.link.is_armed() {
                    return;
                }
                match pt.strip_prefix(b"C;") {
                    Some(cmd) => {
                        let cmd = String::from_utf8_lossy(cmd);
                        if let Some(agent) = command_agent(&cmd, &registered_agents()) {
                            self.ensure_armed(&agent, emit);
                        } else {
                            emit(Signal::UnnamedCommand(command));
                        }
                    }
                    None => emit(Signal::UnnamedCommand(command)),
                }
            }
            Some(b'D') if self.link.is_armed() => {
                self.disarm();
                emit(Signal::Transition(Transition::Exited));
            }
            _ => {}
        }
    }

    fn ensure_armed<F: FnMut(Signal)>(&mut self, agent: &str, emit: &mut F) {
        if self.link.arm() {
            self.status = Status::Working;
            self.last_attention = None;
            emit(Signal::Transition(Transition::Started {
                agent: agent.to_string(),
            }));
        }
    }

    fn set_working<F: FnMut(Signal)>(&mut self, emit: &mut F) {
        if self.status != Status::Working {
            self.status = Status::Working;
            emit(Signal::Transition(Transition::Working));
        }
    }

    /// An OSC notification means attention while an agent runs and a plain
    /// terminal notification otherwise. A hooked agent already reports its own
    /// state, so its OSC notifications are redundant.
    fn generic_notification<F: FnMut(Signal)>(
        &mut self,
        notification: Option<TerminalNotification>,
        emit: &mut F,
    ) {
        if self.link.is_armed() {
            self.generic_attention(emit);
        } else if let Some(notification) = notification {
            self.notify(notification, emit);
        }
    }

    fn bell<F: FnMut(Signal)>(&mut self, emit: &mut F) {
        // A running agent has its own entry; its bell is not a second notification.
        if self.link.is_armed() {
            return;
        }
        let bell = TerminalNotification {
            kind: NotificationKind::Bell,
            title: None,
            body: String::new(),
        };
        self.notify(bell, emit);
    }

    fn notify<F: FnMut(Signal)>(&mut self, notification: TerminalNotification, emit: &mut F) {
        if self.limiter.allow((self.clock)(), &notification) {
            emit(Signal::Notification(notification));
        }
    }

    /// Emits on the transition into `Waiting`. While already waiting, a repeat
    /// is the same moment of attention unless enough time has passed for it to
    /// plausibly be the next turn (agents without hooks never report
    /// `working`, so the status alone cannot tell the two apart).
    fn generic_attention<F: FnMut(Signal)>(&mut self, emit: &mut F) {
        if !self.link.is_armed() || self.link.is_hooked() {
            return;
        }
        let now = (self.clock)();
        let repeat = self.status == Status::Waiting
            && self
                .last_attention
                .is_some_and(|last| now.saturating_duration_since(last) < ATTENTION_REPEAT);
        if repeat {
            return;
        }
        self.status = Status::Waiting;
        self.last_attention = Some(now);
        emit(Signal::Transition(Transition::Attention));
    }

    /// Kitty notification protocol: `99;<metadata>;<payload>`, possibly sent
    /// in chunks that share an `i=` id until a chunk with `d=1` (the default).
    fn handle_osc99(&mut self, pt: &[u8]) -> Option<TerminalNotification> {
        let (meta, payload) = match pt.iter().position(|&c| c == b';') {
            Some(i) => (&pt[..i], &pt[i + 1..]),
            None => (pt, &pt[0..0]),
        };
        let meta = std::str::from_utf8(meta).ok()?;
        let part = kitty_field(meta, "p").unwrap_or("title");
        if part != "title" && part != "body" {
            return None;
        }
        let id = kitty_field(meta, "i").map(str::to_string);
        let done = kitty_field(meta, "d") != Some("0");
        let bytes = if kitty_field(meta, "e") == Some("1") {
            decode_base64(payload)?
        } else {
            payload.to_vec()
        };
        let text = String::from_utf8_lossy(&bytes);
        if self.kitty.id != id {
            self.kitty = KittyPending {
                id,
                ..KittyPending::default()
            };
        }
        let target = if part == "body" {
            &mut self.kitty.body
        } else {
            &mut self.kitty.title
        };
        if target.len() < MAX_NOTIFY_BODY {
            target.push_str(&text);
        }
        if !done {
            return None;
        }
        let KittyPending { title, body, .. } = std::mem::take(&mut self.kitty);
        notification(
            NotificationKind::Osc99,
            Some(title.as_bytes()),
            body.as_bytes(),
        )
    }
}

/// The folder in an OSC 7 body, by the rules of the desktop page's `parseOsc7`.
/// The text is untrusted: another machine's folder and control characters are
/// refused, and nothing here looks at the disk.
pub(super) fn osc7_cwd(body: &[u8], local_host: Option<&str>, windows: bool) -> Option<String> {
    let rest = std::str::from_utf8(body).ok()?.strip_prefix("file://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let foreign = |local: &str| {
        !host.is_empty()
            && !host.eq_ignore_ascii_case("localhost")
            && !host.eq_ignore_ascii_case(local)
    };
    if local_host.is_some_and(foreign) {
        return None;
    }
    let has_drive =
        |path: &str| matches!(path.as_bytes(), [b'/', d, b':', ..] if d.is_ascii_alphabetic());
    // cmd.exe cannot escape `$P`: its paths arrive literal, with backslashes.
    let path = if path.starts_with("/\\\\") || (has_drive(path) && path[3..].starts_with('\\')) {
        path[1..].replace('\\', "/")
    } else {
        let path = percent_encoding::percent_decode_str(path)
            .decode_utf8()
            .map_or_else(|_| path.to_owned(), |decoded| decoded.into_owned());
        match path.as_bytes() {
            _ if has_drive(&path) => path[1..].to_owned(),
            // git-bash reports /c/Users/me.
            [b'/', d] if windows && d.is_ascii_alphabetic() => {
                format!("{}:/", d.to_ascii_uppercase() as char)
            }
            [b'/', d, b'/', ..] if windows && d.is_ascii_alphabetic() => {
                format!("{}:{}", d.to_ascii_uppercase() as char, &path[2..])
            }
            _ => path,
        }
    };
    (!path.chars().any(char::is_control)).then_some(path)
}

/// This machine's name as its shells print it in OSC 7.
pub fn local_host_name() -> String {
    #[cfg(unix)]
    {
        let mut name = [0u8; 256];
        // SAFETY: the buffer is writable for the length given.
        if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
            return String::new();
        }
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        String::from_utf8_lossy(&name[..end]).into_owned()
    }
    #[cfg(not(unix))]
    std::env::var("COMPUTERNAME").unwrap_or_default()
}
