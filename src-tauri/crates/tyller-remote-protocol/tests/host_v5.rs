//! The v5 host messages, frozen.
//!
//! `Sequence numbers are the one decision that cannot be changed later`: an
//! attach resumes at a `seq`, so the wire form of the messages that carry one
//! is committed here as bytes. A field renamed or a variant reordered changes
//! a file; nothing regenerates them silently.
//!
//! To produce them the first time (or after a deliberate, reviewed change to
//! the format): `UPDATE_HOST_V5_FIXTURES=1 cargo test -p tyller-remote-protocol
//! --test host_v5`. The diff of the `.msgpack` files is the review.

use std::path::PathBuf;

use serde::Serialize;
use tyller_remote_protocol::handshake::{
    negotiate, Hello, Mismatch, CAP_HOST, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_WORKSPACE,
    PROTOCOL_VERSION,
};
use tyller_remote_protocol::message::{
    decode, encode, Call, CallId, Envelope, PtyEvent, PtyExitInfo, PtyFacts, PtyInfo, PtySizeReply,
    PtySnapshot,
};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("host-v5")
}

fn facts() -> PtyFacts {
    PtyFacts {
        cwd: Some("/home/me/repo".into()),
        title: Some("me@host: repo".into()),
        agent: Some("claude".into()),
    }
}

fn exit() -> PtyExitInfo {
    PtyExitInfo {
        code: Some(0),
        at_ms: 1_760_000_001_000,
        reason: None,
    }
}

/// One message per file the design note names, in a fixed order.
fn every_fixture() -> Vec<(&'static str, Envelope)> {
    vec![
        (
            "host-list.req",
            Envelope::Request {
                id: 7 as CallId,
                call: Call::HostList,
            },
        ),
        (
            "host-ptys.reply",
            Envelope::Response {
                id: 7,
                result: Ok(tyller_remote_protocol::message::Reply::HostPtys(vec![
                    PtyInfo {
                        id: 3,
                        cols: 120,
                        rows: 30,
                        cwd: Some("/home/me/repo".into()),
                        title: Some("me@host: repo".into()),
                        agent: Some("claude".into()),
                        exit: None,
                        clients: 1,
                        started_ms: 1_760_000_000_000,
                    },
                    PtyInfo {
                        id: 4,
                        cols: 80,
                        rows: 24,
                        cwd: None,
                        title: None,
                        agent: None,
                        exit: Some(exit()),
                        clients: 0,
                        started_ms: 1_759_999_000_000,
                    },
                ])),
            },
        ),
        (
            "pty-attach.req",
            Envelope::Request {
                id: 8,
                call: Call::PtyAttach {
                    id: 3,
                    after_seq: 128,
                },
            },
        ),
        (
            "pty-snapshot-running.reply",
            Envelope::Response {
                id: 8,
                result: Ok(tyller_remote_protocol::message::Reply::PtySnapshot(
                    PtySnapshot {
                        id: 3,
                        sequence: 128,
                        cols: 120,
                        rows: 30,
                        truncated: false,
                        events: vec![
                            PtyEvent::Output {
                                bytes: b"$ ls\r\n".to_vec(),
                            },
                            PtyEvent::Resize {
                                cols: 100,
                                rows: 30,
                            },
                        ],
                        facts: facts(),
                        exit: None,
                    },
                )),
            },
        ),
        (
            "pty-snapshot-exited.reply",
            Envelope::Response {
                id: 8,
                result: Ok(tyller_remote_protocol::message::Reply::PtySnapshot(
                    PtySnapshot {
                        id: 4,
                        sequence: 3,
                        cols: 80,
                        rows: 24,
                        truncated: true,
                        events: vec![PtyEvent::Output { bytes: vec![0x1b] }],
                        facts: PtyFacts::default(),
                        exit: Some(exit()),
                    },
                )),
            },
        ),
        ("pty-detach", Envelope::PtyDetach { id: 3 }),
        (
            "pty-facts",
            Envelope::PtyFacts {
                id: 3,
                facts: facts(),
            },
        ),
        (
            "pty-claim-size.req",
            Envelope::Request {
                id: 9,
                call: Call::PtyClaimSize {
                    id: 3,
                    cols: 100,
                    rows: 30,
                },
            },
        ),
        (
            "pty-size-applied.reply",
            Envelope::Response {
                id: 9,
                result: Ok(tyller_remote_protocol::message::Reply::PtySize(
                    PtySizeReply {
                        cols: 100,
                        rows: 30,
                        applied: true,
                    },
                )),
            },
        ),
        (
            "pty-size-refused.reply",
            Envelope::Response {
                id: 9,
                result: Ok(tyller_remote_protocol::message::Reply::PtySize(
                    PtySizeReply {
                        cols: 120,
                        rows: 30,
                        applied: false,
                    },
                )),
            },
        ),
        (
            "pty-data-seq",
            Envelope::PtyData {
                id: 3,
                seq: 129,
                bytes: b"total 0\r\n".to_vec(),
            },
        ),
    ]
}

#[test]
fn every_v5_message_has_its_frozen_body() {
    let dir = fixtures();
    if std::env::var_os("UPDATE_HOST_V5_FIXTURES").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        for (name, envelope) in every_fixture() {
            std::fs::write(dir.join(name), encode(&envelope).unwrap()).unwrap();
        }
        return;
    }
    for (name, envelope) in every_fixture() {
        let bytes = std::fs::read(dir.join(name))
            .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_HOST_V5_FIXTURES=1)", name));
        assert_eq!(
            decode(&bytes).unwrap(),
            envelope,
            "{name} no longer decodes to the message it froze"
        );
    }
}

#[test]
fn a_v5_fixture_still_round_trips() {
    let dir = fixtures();
    for (name, _) in every_fixture() {
        let bytes = std::fs::read(dir.join(name)).unwrap();
        let decoded = decode(&bytes).unwrap();
        let encoded = encode(&decoded).unwrap();
        assert_eq!(decode(&encoded).unwrap(), decoded, "{name} is not stable");
    }
}

#[test]
fn a_v4_peer_is_refused_with_a_clear_message() {
    let ours = Hello::local("tyller", "0.9.9-dy", &[CAP_HOST, CAP_HOST_REPLAY]);
    let mut old = Hello::local("tyller-agent", "0.9.8-dy", &[CAP_WORKSPACE]);
    old.protocol = PROTOCOL_VERSION - 1;
    let error = negotiate(&ours, &old, &[CAP_HOST]).unwrap_err();
    assert_eq!(
        error,
        Mismatch::Protocol {
            ours: PROTOCOL_VERSION,
            theirs: PROTOCOL_VERSION - 1
        }
    );
    assert!(error.to_string().contains("protocol 4"), "{error}");
    assert!(error.to_string().contains("speaks 5"), "{error}");
}

/// A field this side does not know is not a reason to fail: v5 only grows.
#[test]
fn an_unknown_optional_field_is_accepted() {
    #[derive(Serialize)]
    enum Wider {
        PtyFacts {
            id: u64,
            facts: PtyFacts,
            /// Not in v5 as this side knows it.
            host_build: String,
        },
    }
    let bytes = rmp_serde::to_vec_named(&Wider::PtyFacts {
        id: 3,
        facts: facts(),
        host_build: "0.9.9-dy".into(),
    })
    .unwrap();
    assert_eq!(
        decode(&bytes).unwrap(),
        Envelope::PtyFacts {
            id: 3,
            facts: facts()
        }
    );
}

#[test]
fn the_host_capabilities_are_the_ones_the_design_names() {
    assert_eq!(CAP_HOST, "host.v1");
    assert_eq!(CAP_HOST_REPLAY, "host.replay");
    assert_eq!(CAP_HOST_EXIT_MEMORY, "host.exit-memory");
}

#[test]
fn a_v6_peer_is_refused_with_a_clear_message() {
    let ours = Hello::local("tyller", "0.9.9-dy", &[CAP_HOST]);
    let mut newer = Hello::local("tyller-agent", "0.9.9-dy", &[CAP_WORKSPACE]);
    newer.protocol = PROTOCOL_VERSION + 1;
    let error = negotiate(&ours, &newer, &[CAP_HOST]).unwrap_err();
    assert_eq!(
        error,
        Mismatch::Protocol {
            ours: PROTOCOL_VERSION,
            theirs: PROTOCOL_VERSION + 1
        }
    );
    assert!(error.to_string().contains("protocol 6"), "{error}");
    assert!(error.to_string().contains("speaks 5"), "{error}");
}

#[test]
fn absent_host_capabilities_are_named_one_by_one() {
    let ours = Hello::local("tyller", "0.9.9-dy", &[CAP_HOST]);
    let bare = Hello::local("tyller-agent", "0.9.9-dy", &[CAP_WORKSPACE]);
    for required in [CAP_HOST, CAP_HOST_REPLAY, CAP_HOST_EXIT_MEMORY] {
        assert_eq!(
            negotiate(&ours, &bare, &[required]).unwrap_err(),
            Mismatch::MissingCapability(required.into()),
            "{required} must be refused by name"
        );
    }
    let host_only = Hello::local("tyller-agent", "0.9.9-dy", &[CAP_WORKSPACE, CAP_HOST]);
    assert_eq!(
        negotiate(&ours, &host_only, &[CAP_HOST_REPLAY]).unwrap_err(),
        Mismatch::MissingCapability(CAP_HOST_REPLAY.into())
    );
    assert!(negotiate(&ours, &host_only, &[CAP_HOST]).is_ok());
}
