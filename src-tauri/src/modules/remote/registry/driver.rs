use super::*;

impl Driver {
    pub(super) fn run(mut self, rx: Receiver<Msg>) {
        loop {
            let now = Instant::now();
            let mut wake = now + Duration::from_secs(3600);
            if let Some(at) = self.machine.deadline() {
                wake = wake.min(at);
            }
            if self.machine.state() == &State::Ready {
                wake = wake.min(now + LIVENESS_POLL).min(self.next_heartbeat);
            }
            let msg = match rx.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Timeout) => None,
                // The registry is gone (the app is quitting).
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match msg {
                Some(Msg::Event(event)) => self.apply(event),
                Some(Msg::Linked {
                    attempt,
                    link,
                    roots,
                }) => self.linked(attempt, *link, roots),
                Some(Msg::Heartbeat(result)) => {
                    self.beating = false;
                    match result {
                        Ok(()) => self.apply(Event::HeartbeatOk),
                        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                            self.apply(Event::HeartbeatMissed)
                        }
                        Err(error) => self.apply(Event::Dropped {
                            reason: error.to_string(),
                        }),
                    }
                }
                None => {
                    self.apply(Event::Tick);
                    self.check_link();
                }
            }
        }
    }

    fn apply(&mut self, event: Event) {
        let before = self.machine.state().clone();
        let actions = self.machine.apply(event, Instant::now());
        for action in actions {
            match action {
                Action::Start {
                    attempt,
                    interactive,
                } => self.start(attempt, interactive),
                Action::Close => self.close(),
            }
        }
        let after = self.machine.state().clone();
        if after != before {
            self.publish(after);
        }
    }

    fn publish(&self, state: State) {
        self.shared.log.push(format!("state: {}", describe(&state)));
        *self.shared.state.lock().unwrap_or_else(|p| p.into_inner()) = state.clone();
        (self.notify)(Snapshot {
            host: self.host.as_str().to_string(),
            state,
        });
    }

    fn start(&mut self, attempt: u64, interactive: bool) {
        let (host, connector, shared, tx) = (
            self.host.clone(),
            Arc::clone(&self.connector),
            Arc::clone(&self.shared),
            self.tx.clone(),
        );
        thread::spawn(move || {
            let stage_tx = tx.clone();
            let on_stage = move |stage| {
                let _ = stage_tx.send(Msg::Event(Event::Stage { attempt, stage }));
            };
            let result = connector.connect(&host, interactive, &shared.log, &on_stage);
            let msg = match result.and_then(|link| {
                // The roots go on before anyone can use the connection.
                let (generation, roots) = shared
                    .roots
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                link.workspace.set_roots(roots).map_err(|error| {
                    (
                        format!("could not set the roots: {error}"),
                        Failure::Transient,
                    )
                })?;
                Ok((link, generation))
            }) {
                Ok((link, roots)) => Msg::Linked {
                    attempt,
                    link: Box::new(link),
                    roots,
                },
                Err((reason, failure)) => {
                    shared.log.push(format!("attempt failed: {reason}"));
                    Msg::Event(Event::AttemptFailed {
                        attempt,
                        reason,
                        failure,
                    })
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn linked(&mut self, attempt: u64, link: Link, roots: u64) {
        let Link { workspace, process } = link;
        let workspace = Arc::new(workspace);
        let (generation, current) = self
            .shared
            .roots
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if generation != roots {
            if let Err(error) = workspace.set_roots(current) {
                self.shared
                    .log
                    .push(format!("could not update the roots: {error}"));
            }
        }
        // In place before `Ready` is announced, so whoever reacts to it can
        // use the connection; taken back if the attempt no longer counts.
        {
            let mut generation = self
                .shared
                .generation
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *generation += 1;
        }
        let previous = self
            .shared
            .workspace
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace(workspace);
        self.apply(Event::Connected { attempt });
        if self.machine.state() == &State::Ready && previous.is_none() {
            self.process = process;
            self.next_heartbeat = Instant::now() + HEARTBEAT_EVERY;
        } else {
            *self
                .shared
                .workspace
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = previous;
        }
    }

    fn close(&mut self) {
        {
            let mut generation = self
                .shared
                .generation
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *generation += 1;
        }
        *self
            .shared
            .workspace
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        self.process = None;
    }

    /// While `Ready`: a drop shows as an ended stream or process; otherwise
    /// a heartbeat is due every `HEARTBEAT_EVERY`.
    fn check_link(&mut self) {
        if self.machine.state() != &State::Ready {
            return;
        }
        let workspace = self
            .shared
            .workspace
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let Some(workspace) = workspace else { return };
        if workspace.is_closed() {
            let reason = drop_reason(&self.shared.log.lines());
            self.apply(Event::Dropped { reason });
            return;
        }
        let now = Instant::now();
        if now >= self.next_heartbeat && !self.beating {
            self.beating = true;
            self.next_heartbeat = now + HEARTBEAT_EVERY;
            let tx = self.tx.clone();
            thread::spawn(move || {
                let result = workspace.ping(HEARTBEAT_TIMEOUT).map(|_| ());
                let _ = tx.send(Msg::Heartbeat(result));
            });
        }
    }
}
