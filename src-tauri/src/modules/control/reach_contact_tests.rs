    use super::*;
    use crate::modules::agent_events::test_host::FakeHost;
    #[cfg(unix)]
    use crate::modules::pty::{worker::spawn_probe, PtyState};
    #[cfg(unix)]
    use portable_pty::CommandBuilder;

    fn state_with_runtime() -> ControlState {
        let state = ControlState::default();
        state
            .0
            .runtime
            .set(RuntimeInfo {
                address: "127.0.0.1:0".into(),
                token: "owner-token".into(),
                descriptor_path: PathBuf::from("unused-control.json"),
                cli_path: None,
                launcher_dir: None,
            })
            .ok();
        state
    }

    #[test]
    fn capabilities_over_the_pane_credential_records_contact_for_its_pty() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "capabilities".into(),
            token: env.token,
            method: METHOD_CAPABILITIES.into(),
            params: json!({}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(3) },
        };
        assert_eq!(
            authenticate(&request, &state, host.as_ref()).unwrap(),
            Some(9)
        );
        let contact = state.contact_at(9).unwrap();
        assert_eq!(
            crate::modules::workspace_state::worker_host::reach_label(
                true,
                contact,
                Some(contact),
                None,
                contact,
            ),
            Some("connected")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_hosted_route_acceptance_records_contact_for_its_pty() {
        let ptys = PtyState::default();
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "sleep 2"]);
        let _ended = spawn_probe(&ptys, 9, 3, command);
        let state = ControlState::default();
        assert_eq!(hosted_pane(&ptys, &state, 9), Some(3));
        let contact = state.contact_at(9).unwrap();
        assert_eq!(
            crate::modules::workspace_state::worker_host::reach_label(
                true,
                contact,
                Some(contact),
                None,
                contact,
            ),
            Some("connected")
        );
        assert_eq!(hosted_pane(&ptys, &state, 99), None);
        assert_eq!(state.contact_at(99), None);
    }

    #[test]
    fn a_hook_is_not_a_contact() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "hook-1".into(),
            token: env.token,
            method: METHOD_HOOK.into(),
            params: json!({"agent":"claude","event":"Stop","payload":{}}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(3) },
        };
        assert_eq!(
            authenticate(&request, &state, host.as_ref()).unwrap(),
            Some(9)
        );
        assert_eq!(state.contact_at(9), None);
    }

    #[test]
    fn another_panes_token_does_not_record_contact() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        let request = ControlRequest {
            protocol: PROTOCOL_VERSION,
            id: "wrong-pane".into(),
            token: env.token,
            method: METHOD_CAPABILITIES.into(),
            params: json!({}),
            caller: tyller_control_protocol::CallerContext { pane_id: Some(4) },
        };
        assert!(authenticate(&request, &state, host.as_ref()).is_err());
        assert_eq!(state.contact_at(9), None);
    }

    #[test]
    fn contact_is_dropped_with_its_pane() {
        let state = state_with_runtime();
        let host = FakeHost::new(true);
        let env = state.shell_env(3).unwrap();
        state.activate_shell(&env, 9, host.as_ref());
        state.record_contact(9);
        *host.live.lock().unwrap() = None;
        let next = state.shell_env(3).unwrap();
        state.activate_shell(&next, 10, host.as_ref());
        assert_eq!(state.contact_at(9), None);
    }
