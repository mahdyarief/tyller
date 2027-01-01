use super::*;
use serde_json::{json, Value};

fn parse(action: Value) -> Result<ChatRequest, serde_json::Error> {
    serde_json::from_value(json!({"spaceId":"a","activationEpoch":7,"action":action}))
}

#[test]
fn wire_rejects_identity_and_process_overrides() {
    for action in [
        json!({"kind":"snapshot","owner":"host"}),
        json!({"kind":"memoryRead","generation":1,"document":"index","path":"/private"}),
        json!({"kind":"archive","path":"/tmp/other"}),
        json!({"kind":"sendMessage","request":"1","text":"ok","generation":1,"command":"sh"}),
        json!({"kind":"selectEngine","engine":"codex","generation":1,"program":"/tmp/x"}),
        json!({"kind":"selectEngine","engine":"freebuff","generation":1}),
        json!({"kind":"stop","turn":"t","generation":1,"pty":3}),
    ] {
        assert!(parse(action).is_err());
    }
}

#[test]
fn send_decodes_the_choice_shown_to_the_sender() {
    let request = parse(
        json!({"kind":"sendMessage","request":"1","text":"ok","generation":1,"choiceRevision":3}),
    )
    .unwrap();
    assert!(matches!(
        request.action,
        ChatAction::SendMessage {
            images: _,
            choice_revision: Some(3),
            ..
        }
    ));
}

#[test]
fn input_is_bounded_in_bytes() {
    let send = |text: &str| {
        parse(json!({"kind":"sendMessage","request":"1","text":text,"generation":1})).unwrap()
    };
    assert!(validate(&send(" ")).is_err());
    assert!(validate(&send(&"a".repeat(INPUT_BYTES))).is_ok());
    assert!(validate(&send(&"é".repeat(INPUT_BYTES / 2 + 1))).is_err());
}

#[test]
fn view_is_required_and_each_additional_right_is_independent() {
    let actions = [
        ChatAction::MemoryRead {
            generation: 1,
            document: "index".into(),
        },
        ChatAction::MemorySave {
            generation: 1,
            document: "index".into(),
            revision: "r".into(),
            text: "".into(),
        },
        ChatAction::MemoryUndo {
            generation: 1,
            undo: "u".into(),
        },
        ChatAction::Snapshot {},
        ChatAction::Updates {
            cursor: "key".into(),
        },
        ChatAction::Page { before: 8 },
        ChatAction::Search {
            query: "cari".into(),
            before: None,
        },
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "1".into(),
            text: "a".into(),
            generation: 1,
        },
        ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            request: "2".into(),
            text: "/clear".into(),
            generation: 1,
        },
        ChatAction::AnswerTask(TaskAnswer {
            task: 1,
            revision: 1,
            text: "ok".into(),
            close: false,
            ..Default::default()
        }),
        ChatAction::Stop {
            turn: "t".into(),
            generation: 1,
        },
        ChatAction::SetChoice {
            engine: ChatEngine::Codex,
            effort: Some("high".into()),
            choice_revision: Some(1),
            model: None,
            generation: 1,
            revision: 1,
        },
        ChatAction::SelectEngine {
            engine: ChatEngine::Codex,
            generation: 1,
        },
    ];
    for bits in 0..16 {
        let grant = OrchestrationGrant {
            view: bits & 1 != 0,
            assign: bits & 2 != 0,
            stop: bits & 4 != 0,
            manage: bits & 8 != 0,
            approve: true,
            ..Default::default()
        };
        assert!(!permitted(&grant, &ChatAction::Archive {}));
        assert_eq!(
            actions.each_ref().map(|a| permitted(&grant, a)),
            [1, 9, 9, 1, 1, 1, 1, 3, 3, 3, 5, 9, 9].map(|mask| bits & mask == mask)
        );
    }
}

#[test]
fn terminal_results_are_final_even_after_interrupt() {
    use TurnState::*;
    assert!(Accepted.allows(Queued) && Queued.allows(Running));
    assert!(Running.allows(Uncertain));
    for end in [Completed, Failed, Cancelled, Uncertain] {
        for next in [
            Accepted,
            Queued,
            Running,
            AwaitingApproval,
            Completed,
            Failed,
            Cancelled,
            Uncertain,
        ] {
            assert!(!end.allows(next));
        }
    }
}

#[test]
fn bot_owner_includes_root_and_activation() {
    let owner = |root: &str, epoch| {
        Owner::Bot(
            SpaceKey {
                id: "a".into(),
                root: root.into(),
            },
            epoch,
        )
    };
    assert_ne!(owner("/a", 1), owner("/b", 1));
    assert_ne!(owner("/a", 1), owner("/a", 2));
    assert_ne!(owner("/a", 1), Owner::Terminal(1));
}

#[test]
fn only_scoped_tools_are_recognized() {
    for name in ["task_list", "agent_list", "agent_status"] {
        assert!(grant::ReadTool::parse(name).is_ok());
    }
    for name in [
        "task_complete",
        "agent_start",
        "agent_stop",
        "shell",
        "agent_status ",
    ] {
        assert!(grant::ReadTool::parse(name).is_err());
    }
}

#[test]
fn search_is_bounded_and_allowed_for_read_only_history() {
    for query in ["".to_owned(), " ".into(), "é".repeat(129)] {
        let request = parse(json!({"kind":"search","query":query})).unwrap();
        assert!(validate(&request).is_err());
    }
    let request = parse(json!({"kind":"search","query":"cari"})).unwrap();
    assert!(validate(&request).is_ok());
    assert!(space_allows(None, &request.action));
}

#[test]
fn readers_can_only_fetch_sent_images() {
    let mut grant = OrchestrationGrant {
        view: true,
        ..Default::default()
    };
    let stage = ChatAction::AddImage {
        generation: 1,
        data: String::new(),
    };
    let read = ChatAction::ReadImage {
        turn: "t".into(),
        id: "i".into(),
    };
    assert!(permitted(&grant, &read));
    assert!(!permitted(&grant, &stage));
    grant.assign = true;
    assert!(permitted(&grant, &stage));
    grant.view = false;
    assert!(!permitted(&grant, &stage));
    assert!(!permitted(&grant, &read));
}

#[test]
fn space_chats_wire_routes_and_handover() {
    for action in [
        json!({"kind":"snapshot"}),
        json!({"kind":"createChat","revision":0}),
        json!({"kind":"handoffChat","revision":2,"target":"base"}),
    ] {
        let request: ChatRequest = serde_json::from_value(json!({
            "spaceId":"a","activationEpoch":7,"chatId":"base","action":action
        }))
        .unwrap();
        assert!(validate(&request).is_ok());
    }
}

#[test]
fn space_chats_reads_never_grant_transfers() {
    let mut rights = OrchestrationGrant {
        view: true,
        assign: true,
        ..Default::default()
    };
    let move_chat = ChatAction::HandoffChat {
        revision: 1,
        target: "base".into(),
    };
    assert!(permitted(&rights, &ChatAction::LocateTurn { seq: 7 }));
    assert!(!permitted(&rights, &move_chat));
    assert!(!permitted(&rights, &ChatAction::CreateChat { revision: 1 }));
    rights.manage = true;
    assert!(permitted(&rights, &move_chat));
    rights.view = false;
    assert!(!permitted(&rights, &move_chat));
    assert!(!permitted(&rights, &ChatAction::LocateTurn { seq: 7 }));
}

#[test]
fn ending_an_interruption_requires_all_owner_controls() {
    let action = ChatAction::EndReply {
        turn: "t".into(),
        seq: 4,
        generation: 1,
    };
    for flags in 0..16 {
        let rights = OrchestrationGrant {
            view: flags & 1 != 0,
            manage: flags & 2 != 0,
            stop: flags & 4 != 0,
            assign: flags & 8 != 0,
            ..Default::default()
        };
        assert_eq!(permitted(&rights, &action), flags == 15);
    }
}
