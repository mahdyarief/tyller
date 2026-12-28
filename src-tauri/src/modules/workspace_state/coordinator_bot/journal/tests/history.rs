use super::*;

#[test]
fn searches_beyond_live_page_and_skips_superseded_answers() {
    let f = Fixture::new();
    let mut j = f.open();
    f.send(&mut *j, "Periksa LAPORAN").unwrap();
    append(&mut *j, state(Running));
    for batch in 1..=2 {
        append(
            &mut *j,
            ChatItem::Assistant {
                batch: Some(batch),
                text: "Laporan".into(),
                partial: batch == 1,
                truncated: false,
            },
        );
    }
    for n in 0..60 {
        append(
            &mut *j,
            ChatItem::Worker {
                run: "worker".into(),
                task: None,
                summary: format!("laporan {n}"),
            },
        );
    }
    let mut all = Vec::new();
    let mut cursor = None;
    loop {
        let ChatReply::Search { hits, before } = j.search("LaPoRaN", cursor).unwrap() else {
            panic!()
        };
        assert!(hits.len() <= 20);
        all.extend(hits);
        if before.is_none() {
            break;
        }
        cursor = before;
    }
    assert_eq!(all.len(), 62);
    assert!(all.windows(2).all(|pair| pair[0].seq > pair[1].seq));
    assert_eq!(all[60].who, "Coordinator");
    assert_eq!(all[61].who, "You");
}
