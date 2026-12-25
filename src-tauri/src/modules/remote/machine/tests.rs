    use super::*;

    struct Run {
        machine: Machine,
        now: Instant,
    }

    impl Run {
        fn new() -> Self {
            Self {
                machine: Machine::default(),
                now: Instant::now(),
            }
        }
        fn on(&mut self, event: Event) -> Vec<Action> {
            self.machine.apply(event, self.now)
        }
        fn later(&mut self, by: Duration) -> Vec<Action> {
            self.now += by;
            self.on(Event::Tick)
        }
        fn attempt(&self) -> u64 {
            self.machine.attempt
        }
        fn state(&self) -> &State {
            self.machine.state()
        }
        fn up(&mut self) {
            assert_eq!(
                self.on(Event::Connect),
                [Action::Start {
                    attempt: 1,
                    interactive: true
                }]
            );
            let attempt = self.attempt();
            self.on(Event::Connected { attempt });
            assert_eq!(self.state(), &State::Ready);
        }
        fn fail(&mut self, failure: Failure) -> Vec<Action> {
            let attempt = self.attempt();
            self.on(Event::AttemptFailed {
                attempt,
                reason: "why".into(),
                failure,
            })
        }
    }

    #[test]
    fn a_connect_goes_through_its_stages_to_ready() {
        let mut run = Run::new();
        assert_eq!(
            run.on(Event::Connect),
            [Action::Start {
                attempt: 1,
                interactive: true
            }]
        );
        assert_eq!(run.state(), &State::Connecting);
        run.on(Event::Stage {
            attempt: 1,
            stage: Stage::Installing(2_863_928),
        });
        assert_eq!(run.state(), &State::Installing { bytes: 2_863_928 });
        run.on(Event::Stage {
            attempt: 1,
            stage: Stage::Handshaking,
        });
        assert_eq!(run.state(), &State::Handshaking);
        assert_eq!(run.on(Event::Connected { attempt: 1 }), []);
        assert_eq!(run.state(), &State::Ready);
        // Connecting again while up does nothing.
        assert_eq!(run.on(Event::Connect), []);
    }

    #[test]
    fn a_first_connect_that_fails_stays_failed_even_if_transient() {
        let mut run = Run::new();
        run.on(Event::Connect);
        run.on(Event::Stage {
            attempt: 1,
            stage: Stage::Installing(10),
        });
        assert_eq!(run.fail(Failure::Transient), [Action::Close]);
        assert_eq!(
            run.state(),
            &State::Failed {
                reason: "why".into()
            }
        );
        assert_eq!(run.later(Duration::from_secs(3600)), []);
        // The user retries.
        assert_eq!(
            run.on(Event::Connect),
            [Action::Start {
                attempt: 2,
                interactive: true
            }]
        );
    }

    #[test]
    fn a_drop_reconnects_with_backoff_and_without_prompting() {
        let mut run = Run::new();
        run.up();
        assert_eq!(
            run.on(Event::Dropped {
                reason: "reset".into()
            }),
            [Action::Close]
        );
        assert!(
            matches!(run.state(), State::Reconnecting { retry: 0, reason, .. } if reason == "reset")
        );
        let mut waits = Vec::new();
        for _ in 0..7 {
            // Nothing happens before the deadline...
            let wait = run.machine.deadline().unwrap() - run.now;
            assert_eq!(run.later(wait - Duration::from_millis(1)), []);
            // ...then an automatic attempt, which fails transiently.
            let actions = run.later(Duration::from_millis(1));
            assert!(
                matches!(
                    actions[..],
                    [Action::Start {
                        interactive: false,
                        ..
                    }]
                ),
                "{actions:?}"
            );
            waits.push(wait.as_secs());
            run.fail(Failure::Transient);
        }
        assert_eq!(waits, [1, 2, 5, 10, 30, 30, 30]);
    }

    #[test]
    fn a_reconnect_that_succeeds_is_ready_and_resets_the_backoff() {
        let mut run = Run::new();
        run.up();
        run.on(Event::Dropped {
            reason: "reset".into(),
        });
        run.later(Duration::from_secs(1));
        run.fail(Failure::Transient);
        run.later(Duration::from_secs(2));
        let attempt = run.attempt();
        run.on(Event::Connected { attempt });
        assert_eq!(run.state(), &State::Ready);
        run.on(Event::Dropped {
            reason: "again".into(),
        });
        assert_eq!(
            run.machine.deadline().unwrap() - run.now,
            Duration::from_secs(1)
        );
    }

    #[test]
    fn a_refused_login_while_reconnecting_stops_retrying() {
        let mut run = Run::new();
        run.up();
        run.on(Event::Dropped {
            reason: "reset".into(),
        });
        run.later(Duration::from_secs(1));
        assert_eq!(run.fail(Failure::Permanent), [Action::Close]);
        assert_eq!(
            run.state(),
            &State::Failed {
                reason: "why".into()
            }
        );
        assert_eq!(run.machine.deadline(), None);
        assert_eq!(run.later(Duration::from_secs(3600)), []);
    }

    #[test]
    fn a_drop_during_install_is_a_failed_attempt() {
        let mut run = Run::new();
        run.up();
        run.on(Event::Dropped {
            reason: "reset".into(),
        });
        run.later(Duration::from_secs(1));
        let attempt = run.attempt();
        run.on(Event::Stage {
            attempt,
            stage: Stage::Installing(10),
        });
        // The session ends mid-upload: transient, so the retry continues.
        run.fail(Failure::Transient);
        assert!(matches!(run.state(), State::Reconnecting { retry: 1, .. }));
    }

    #[test]
    fn disconnecting_stops_everything_and_late_results_are_ignored() {
        let mut run = Run::new();
        run.on(Event::Connect);
        assert_eq!(run.on(Event::Disconnect), [Action::Close]);
        assert_eq!(run.state(), &State::Idle);
        // The cancelled attempt reports in late.
        run.on(Event::Connected { attempt: 1 });
        run.on(Event::Stage {
            attempt: 1,
            stage: Stage::Handshaking,
        });
        assert_eq!(run.state(), &State::Idle);
        assert_eq!(run.on(Event::Disconnect), []);
    }

    #[test]
    fn disconnecting_while_reconnecting_cancels_the_retry() {
        let mut run = Run::new();
        run.up();
        run.on(Event::Dropped {
            reason: "reset".into(),
        });
        assert_eq!(run.on(Event::Disconnect), [Action::Close]);
        assert_eq!(run.machine.deadline(), None);
        assert_eq!(run.later(Duration::from_secs(60)), []);
        assert_eq!(run.state(), &State::Idle);
    }

    #[test]
    fn the_user_can_reconnect_now_instead_of_waiting() {
        let mut run = Run::new();
        run.up();
        run.on(Event::Dropped {
            reason: "reset".into(),
        });
        assert_eq!(
            run.on(Event::Connect),
            [Action::Start {
                attempt: 2,
                interactive: true
            }]
        );
        // A user's attempt that fails is shown, not retried.
        run.fail(Failure::Transient);
        assert!(matches!(run.state(), State::Failed { .. }));
    }

    #[test]
    fn three_missed_heartbeats_drop_the_connection() {
        let mut run = Run::new();
        run.up();
        run.on(Event::HeartbeatMissed);
        run.on(Event::HeartbeatMissed);
        run.on(Event::HeartbeatOk);
        run.on(Event::HeartbeatMissed);
        run.on(Event::HeartbeatMissed);
        assert_eq!(run.state(), &State::Ready);
        assert_eq!(run.on(Event::HeartbeatMissed), [Action::Close]);
        assert!(
            matches!(run.state(), State::Reconnecting { reason, .. } if reason.contains("heartbeats"))
        );
        // Heartbeats mean nothing when not connected.
        assert_eq!(run.on(Event::HeartbeatMissed), []);
    }

    #[test]
    fn the_state_serializes_for_the_ui() {
        assert_eq!(
            serde_json::to_value(State::Installing { bytes: 5 }).unwrap(),
            serde_json::json!({ "state": "installing", "bytes": 5 })
        );
        let reconnecting = State::Reconnecting {
            retry: 2,
            at: Instant::now(),
            reason: "reset".into(),
        };
        assert_eq!(
            serde_json::to_value(reconnecting).unwrap(),
            serde_json::json!({ "state": "reconnecting", "retry": 2, "reason": "reset" })
        );
    }
