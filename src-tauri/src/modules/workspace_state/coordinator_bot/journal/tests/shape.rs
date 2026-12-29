use super::*;

fn shaped(batch: u64, text: String) -> ChatItem {
    ChatItem::Assistant {
        batch: Some(batch),
        partial: false,
        truncated: false,
        shape: Some(ReplyShape {
            version: ReplyShape::VERSION,
            total: 1,
            steps: vec![ReplyStep {
                label: "Read".into(),
                at: 7,
            }],
            answer: Some(ReplyRange { start: 7, end: 11 }),
        }),
        text,
    }
}

fn answers(j: &dyn Journal) -> Vec<(String, Option<ReplyShape>)> {
    j.page(None)
        .unwrap()
        .records
        .into_iter()
        .filter_map(|r| match r.item {
            ChatItem::Assistant { text, shape, .. } => Some((text, shape)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_shape_survives_a_restart_and_stays_out_of_search() {
    let f = Fixture::new();
    let mut j = f.running();
    append(&mut *j, shaped(3, "note\n\ndone".into()));
    drop(j);
    let j = f.open();
    let rows = answers(&*j);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "note\n\ndone");
    assert_eq!(rows[0].1.as_ref().unwrap().steps[0].label, "Read");
    let hits = |query| match j.search(query, None).unwrap() {
        ChatReply::Search { hits, .. } => hits.len(),
        _ => panic!(),
    };
    assert_eq!((hits("done"), hits("Read")), (1, 0));
}

#[test]
fn an_answer_split_over_records_keeps_its_text_and_drops_the_shape() {
    let f = Fixture::new();
    let mut j = f.running();
    let text = "é\n".repeat(RECORD_BYTES / 3);
    append(&mut *j, shaped(3, text.clone()));
    let rows = answers(&*j);
    assert!(rows.len() > 1 && rows.iter().all(|(_, shape)| shape.is_none()));
    assert_eq!(rows.into_iter().map(|r| r.0).collect::<String>(), text);
}

#[test]
fn old_records_and_old_readers_agree() {
    let old = r#"{"kind":"assistant","batch":3,"text":"hi","partial":false,"truncated":false}"#;
    let item: ChatItem = serde_json::from_str(old).unwrap();
    assert!(matches!(item, ChatItem::Assistant { shape: None, .. }));
    assert_eq!(serde_json::to_string(&item).unwrap(), old);
}

#[test]
fn a_continued_turn_shows_only_the_shape_of_its_last_batch() {
    let f = Fixture::new();
    let mut j = f.running();
    let bot = |j: &mut dyn Journal, item| {
        let mut r = record(item);
        r.source = "bot".into();
        j.append(r, Durability::Sync).unwrap();
    };
    let turn = |state, reason: &str| ChatItem::Turn {
        context: None,
        stats: None,
        state,
        reason: Some(reason.into()),
    };
    let cut = ChatItem::Assistant {
        batch: Some(3),
        text: "half".into(),
        partial: true,
        truncated: false,
        shape: None,
    };
    bot(&mut *j, cut);
    bot(&mut *j, turn(Uncertain, "engine_exit"));
    drop(j);
    let mut j = f.open();
    bot(&mut *j, turn(Running, "continuing"));
    bot(&mut *j, shaped(6, "note\n\ndone".into()));
    let rows = answers(&*j);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "note\n\ndone");
    assert!(rows[0].1.is_some());
}
