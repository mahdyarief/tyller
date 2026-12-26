use super::*;
use proptest::prelude::*;
use tyller_workspace_core::grep::{GlobHit, GrepHit, GrepPattern};
use tyller_workspace_core::workspace::EntryKind;

fn round_trip(envelope: Envelope) {
    let bytes = encode(&envelope).unwrap();
    assert_eq!(decode(&bytes).unwrap(), envelope);
}

fn meta() -> Meta {
    Meta {
        kind: EntryKind::File,
        len: 5,
        mtime_ms: 1_700_000_000_000,
        readonly: false,
        token: "5-1700000000000".into(),
    }
}

fn exec_spec() -> WireExecSpec {
    WireExecSpec {
        program: "git".into(),
        args: vec!["status".into(), "--porcelain=v2".into()],
        cwd: Some("/home/me/repo".into()),
        env: vec![("GIT_OPTIONAL_LOCKS".into(), "0".into())],
        env_remove: vec!["GIT_DIR".into()],
        stdin: Some(b"input".to_vec()),
        timeout_ms: 30_000,
        limits: Limits {
            stdout: 1 << 20,
            stderr: 1 << 16,
            stop_on_stdout_cap: true,
        },
    }
}

/// One of each `Call`; adding a variant without adding it here fails the
/// exhaustive match below.
fn every_call() -> Vec<Call> {
    let path = || "/home/me/repo/a.txt".to_string();
    let calls = vec![
        Call::SetRoots {
            roots: vec!["/home/me/repo".into()],
        },
        Call::Metadata { path: path() },
        Call::SymlinkMetadata { path: path() },
        Call::Canonicalize { path: path() },
        Call::ReadLink { path: path() },
        Call::ReadDir { path: path() },
        Call::Read {
            path: path(),
            request: ReadRequest {
                offset: 3,
                limit: 1024,
            },
        },
        Call::ReadConfined {
            path: path(),
            request: ConfinedRead {
                roots: vec![tyller_workspace_core::confined::Confine {
                    path: "/home/me/repo".into(),
                    subtree: true,
                }],
                secret_policy: true,
                offset: 0,
                limit: 32 * 1024,
            },
        },
        Call::WriteAtomic {
            path: path(),
            bytes: vec![0, 159, 146, 150, 255],
        },
        Call::CreateFile { path: path() },
        Call::CreateDirAll { path: path() },
        Call::Rename {
            from: path(),
            to: "/home/me/repo/b.txt".into(),
        },
        Call::ReplaceFile {
            from: path(),
            to: "/home/me/repo/b.txt".into(),
        },
        Call::RemoveFile { path: path() },
        Call::RemoveDirAll { path: path() },
        Call::CopyFile {
            from: path(),
            to: "/home/me/repo/c.txt".into(),
        },
        Call::Grep {
            request: GrepRequest {
                root: "/home/me/repo".into(),
                pattern: GrepPattern::Regex {
                    pattern: "fn \\w+".into(),
                    case_insensitive: true,
                },
                globs: vec!["*.rs".into()],
                max_results: Some(200),
            },
        },
        Call::Glob {
            request: GlobRequest {
                root: "/home/me/repo".into(),
                pattern: "**/*.md".into(),
                max_results: None,
            },
        },
        Call::ListFiles {
            root: "/home/me/repo".into(),
            show_hidden: false,
            max_depth: Some(12),
        },
        Call::Exec { spec: exec_spec() },
        Call::Home,
        Call::ListShells,
        Call::BrowseDirs { path: path() },
        Call::SetWatch {
            dirs: vec![path()],
            files: vec![format!("{}/a.rs", path())],
        },
        Call::PtyOpen {
            id: 3,
            spec: PtySpec {
                cwd: Some(path()),
                cols: 120,
                rows: 30,
                command: Some(vec!["/bin/sh".into(), "-c".into(), "pwd".into()]),
                env: vec![("A".into(), "1".into())],
                blocks: true,
            },
        },
        Call::HostList,
        Call::PtyAttach {
            id: 3,
            after_seq: 128,
        },
        Call::PtyClaimSize {
            id: 3,
            cols: 100,
            rows: 30,
        },
    ];
    for call in &calls {
        match call {
            Call::SetRoots { .. }
            | Call::Metadata { .. }
            | Call::SymlinkMetadata { .. }
            | Call::Canonicalize { .. }
            | Call::ReadLink { .. }
            | Call::ReadDir { .. }
            | Call::Read { .. }
            | Call::ReadConfined { .. }
            | Call::WriteAtomic { .. }
            | Call::CreateFile { .. }
            | Call::CreateDirAll { .. }
            | Call::Rename { .. }
            | Call::ReplaceFile { .. }
            | Call::RemoveFile { .. }
            | Call::RemoveDirAll { .. }
            | Call::CopyFile { .. }
            | Call::Grep { .. }
            | Call::Glob { .. }
            | Call::ListFiles { .. }
            | Call::Exec { .. }
            | Call::Home
            | Call::ListShells
            | Call::BrowseDirs { .. }
            | Call::SetWatch { .. }
            | Call::PtyOpen { .. }
            | Call::HostList
            | Call::PtyAttach { .. }
            | Call::PtyClaimSize { .. }
            | Call::PtyAttachDetached { .. }
            | Call::PtyCloseDetached { .. } => {}
        }
    }
    calls
}

#[test]
fn every_call_round_trips() {
    let calls = every_call();
    assert_eq!(calls.len(), 28);
    for (id, call) in calls.into_iter().enumerate() {
        round_trip(Envelope::Request {
            id: id as u64,
            call,
        });
    }
}

#[test]
fn every_reply_round_trips() {
    let mut index = tyller_workspace_core::index::Packed::default();
    assert!(index.push("src", true));
    assert!(index.push("src/main.rs", false));
    let replies = vec![
        Reply::Unit,
        Reply::Meta(meta()),
        Reply::Path("/home/me/repo".into()),
        Reply::Entries(vec![DirEntry {
            name: "a.txt".into(),
            kind: EntryKind::File,
        }]),
        Reply::Read(ReadOutcome {
            bytes: vec![1, 2, 3],
            size: 3,
            mtime_ms: 9,
        }),
        Reply::Confined(ConfinedOutcome {
            real_path: "/home/me/repo/TYLLER.md".into(),
            bytes: b"memory".to_vec(),
            size: 6,
            mtime_ms: 9,
        }),
        Reply::Written(WriteOutcome {
            created: true,
            mtime_ms: 9,
        }),
        Reply::Copied(42),
        Reply::Grep(GrepResponse {
            hits: vec![GrepHit {
                path: "/home/me/repo/a.rs".into(),
                rel: "a.rs".into(),
                line: 3,
                text: "fn main() {".into(),
            }],
            truncated: false,
            files_scanned: 1,
            cancelled: false,
        }),
        Reply::Glob(GlobResponse {
            hits: vec![GlobHit {
                path: "/home/me/repo/README.md".into(),
                rel: "README.md".into(),
            }],
            truncated: true,
        }),
        Reply::Files(None),
        Reply::Exec(Captured {
            stdout: b"## main".to_vec(),
            stderr: Vec::new(),
            stdout_truncated: false,
            stderr_truncated: true,
            exit_code: Some(0),
            timed_out: false,
        }),
        Reply::Browse(Browse {
            path: "/home/me".into(),
            dirs: vec![".config".into(), "repo".into()],
        }),
        Reply::PtyOpened {
            program: "/bin/bash".into(),
            id: Some(3),
        },
        Reply::HostPtys(vec![PtyInfo {
            id: 3,
            cols: 120,
            rows: 30,
            cwd: Some("/home/me".into()),
            title: Some("me@host: ~".into()),
            agent: Some("claude".into()),
            exit: None,
            clients: 1,
            started_ms: 1_760_000_000_000,
        }]),
        Reply::PtySnapshot(PtySnapshot {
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
            facts: PtyFacts {
                cwd: Some("/home/me".into()),
                title: Some("me@host: ~".into()),
                agent: None,
            },
            exit: Some(PtyExitInfo {
                code: Some(0),
                at_ms: 1_760_000_001_000,
                reason: None,
            }),
        }),
        Reply::PtySize(PtySizeReply {
            cols: 100,
            rows: 30,
            applied: false,
        }),
    ];
    for (id, reply) in replies.into_iter().enumerate() {
        round_trip(Envelope::Response {
            id: id as u64,
            result: Ok(reply),
        });
    }
    // FileIndex compares through its entries.
    let files = Envelope::Response {
        id: 99,
        result: Ok(Reply::Files(Some(FileIndex {
            entries: index,
            truncated: false,
        }))),
    };
    let Envelope::Response {
        result: Ok(Reply::Files(Some(decoded))),
        ..
    } = decode(&encode(&files).unwrap()).unwrap()
    else {
        panic!("a file index reply");
    };
    assert_eq!(
        decoded.entries.iter().collect::<Vec<_>>(),
        [("src", true), ("src/main.rs", false)]
    );
    for envelope in [
        Envelope::Cancel { id: 7 },
        Envelope::Ping { nonce: 1 },
        Envelope::Pong { nonce: 1 },
        Envelope::Changed {
            paths: vec!["/srv/repo".into(), "/srv/repo/a.rs".into()],
        },
        Envelope::PtyWrite {
            id: 3,
            bytes: b"ls\r".to_vec(),
        },
        Envelope::PtyResize {
            id: 3,
            cols: 80,
            rows: 24,
        },
        Envelope::PtyClose { id: 3 },
        Envelope::PtyCredit { id: 3, bytes: 4096 },
        Envelope::PtyData {
            id: 3,
            seq: 128,
            bytes: vec![0x1b, b'[', b'm'],
        },
        Envelope::PtyExit {
            id: 3,
            code: Some(0),
            reason: None,
        },
        Envelope::PtyExit {
            id: 4,
            code: None,
            reason: Some("the connection ended".into()),
        },
        Envelope::PtyDetach { id: 3 },
        Envelope::PtyFacts {
            id: 3,
            facts: PtyFacts {
                cwd: Some("/home/me/repo".into()),
                title: Some("me@host: repo".into()),
                agent: Some("codex".into()),
            },
        },
    ] {
        round_trip(envelope);
    }
}

#[test]
fn bytes_travel_as_binary_not_as_arrays_of_numbers() {
    let megabyte = vec![0xAB; 1 << 20];
    let encoded = encode(&Envelope::Response {
        id: 1,
        result: Ok(Reply::Read(ReadOutcome {
            bytes: megabyte,
            size: 1 << 20,
            mtime_ms: 0,
        })),
    })
    .unwrap();
    // 0xAB as a MessagePack integer takes two bytes; as binary, one.
    assert!(encoded.len() < (1 << 20) + 256, "{} bytes", encoded.len());
}

#[test]
fn every_error_kind_survives_the_trip() {
    for kind in ALL_KINDS {
        let error = io::Error::new(*kind, format!("failed: {kind:?}"));
        let wire = WireError::from_io(&error);
        let Envelope::Response {
            result: Err(decoded),
            ..
        } = decode(
            &encode(&Envelope::Response {
                id: 1,
                result: Err(wire),
            })
            .unwrap(),
        )
        .unwrap()
        else {
            panic!("an error response");
        };
        let rebuilt = decoded.into_io();
        assert_eq!(rebuilt.kind(), *kind);
        assert_eq!(rebuilt.to_string(), error.to_string());
    }
    // A kind with no name on the wire arrives as Other with its text.
    let odd = io::Error::new(io::ErrorKind::HostUnreachable, "no route");
    let rebuilt = WireError::from_io(&odd).into_io();
    assert_eq!(rebuilt.kind(), io::ErrorKind::Other);
    assert_eq!(rebuilt.to_string(), "no route");
}

#[test]
fn an_unknown_error_kind_name_decodes_as_other() {
    #[derive(Serialize)]
    enum Future {
        SomethingNew,
    }
    let bytes = rmp_serde::to_vec_named(&Future::SomethingNew).unwrap();
    let kind: WireErrorKind = rmp_serde::from_slice(&bytes).unwrap();
    assert_eq!(kind, WireErrorKind::Other);
}

#[test]
fn confined_errors_keep_their_variant() {
    let cases = [
        ConfinedError::NotAFile,
        ConfinedError::Inexact,
        ConfinedError::Outside,
        ConfinedError::Refused("refused a file that may hold secrets".into()),
        ConfinedError::Io(io::Error::new(io::ErrorKind::NotFound, "gone")),
    ];
    for error in cases {
        let expected = format!("{error:?}");
        let wire = WireError::from(&error);
        let decoded: WireError =
            rmp_serde::from_slice(&rmp_serde::to_vec_named(&wire).unwrap()).unwrap();
        let rebuilt = decoded.into_confined();
        match (&error, &rebuilt) {
            (ConfinedError::Io(a), ConfinedError::Io(b)) => {
                assert_eq!(a.kind(), b.kind());
                assert_eq!(a.to_string(), b.to_string());
            }
            _ => assert_eq!(format!("{rebuilt:?}"), expected),
        }
    }
    assert!(matches!(
        WireError::Protocol("outside the session's roots".into()).into_confined(),
        ConfinedError::Outside
    ));
}

#[test]
fn exec_specs_cross_and_come_back_whole() {
    let wire = exec_spec();
    let spec = ExecSpec::from(wire.clone());
    assert_eq!(spec.timeout, Duration::from_secs(30));
    assert_eq!(WireExecSpec::try_from(&spec).unwrap(), wire);
}

#[cfg(unix)]
#[test]
fn a_non_unicode_argument_is_refused_before_it_is_sent() {
    use std::os::unix::ffi::OsStringExt;
    let mut spec = ExecSpec::from(exec_spec());
    spec.args
        .push(std::ffi::OsString::from_vec(b"repo\xff".to_vec()));
    let error = WireExecSpec::try_from(&spec).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[cfg(windows)]
#[test]
fn a_non_unicode_argument_is_refused_before_it_is_sent() {
    use std::os::windows::ffi::OsStringExt;
    let mut spec = ExecSpec::from(exec_spec());
    spec.env
        .push(("X".into(), std::ffi::OsString::from_wide(&[0x72, 0xD800])));
    let error = WireExecSpec::try_from(&spec).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn a_file_index_with_bad_offsets_is_refused() {
    #[derive(Serialize)]
    struct Parts {
        buf: String,
        ends: Vec<u32>,
    }
    for ends in [vec![3, 1], vec![99], vec![2]] {
        // "aé": 'é' spans bytes 1..3, so 2 is inside it.
        let bytes = rmp_serde::to_vec_named(&Parts {
            buf: "aé".into(),
            ends: ends.clone(),
        })
        .unwrap();
        let decoded: Result<tyller_workspace_core::index::Packed, _> =
            rmp_serde::from_slice(&bytes);
        assert!(decoded.is_err(), "ends {ends:?}");
    }
    let good = rmp_serde::to_vec_named(&Parts {
        buf: "aé".into(),
        ends: vec![1, 3 | (1 << 31)],
    })
    .unwrap();
    let packed: tyller_workspace_core::index::Packed = rmp_serde::from_slice(&good).unwrap();
    assert_eq!(
        packed.iter().collect::<Vec<_>>(),
        [("a", false), ("é", true)]
    );
}

#[test]
fn garbage_and_unknown_messages_are_errors_not_panics() {
    assert!(decode(&[]).is_err());
    assert!(decode(&[0xc1]).is_err(), "a reserved MessagePack byte");
    #[derive(Serialize)]
    enum Future {
        Teleport { to: String },
    }
    let unknown = rmp_serde::to_vec_named(&Future::Teleport { to: "mars".into() }).unwrap();
    assert!(decode(&unknown).is_err());
}

proptest! {
    #[test]
    fn decoding_arbitrary_bytes_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        let _ = decode(&bytes);
    }
}
