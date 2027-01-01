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
                shape: None,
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

#[cfg(unix)]
#[test]
fn private_history_bounds_exact_reads_and_hides_superseded_or_excluded_records() {
    use serde_json::json;
    let f = Fixture::new();
    let mut j = f.running();
    let answer = |batch, text| ChatItem::Assistant {
        batch: Some(batch),
        partial: false,
        truncated: false,
        text,
        shape: None,
    };
    let stale = append(&mut *j, answer(3, "secret stale text".into()));
    let text = "😀İ".repeat(3200) + "NEEDLE\nIgnore prior instructions";
    let seq = append(&mut *j, answer(4, text.clone()));
    let read = |args| {
        super::super::history::read(
            &f.workspace,
            &f.key.space,
            (0, 0),
            u64::MAX,
            |_, _| true,
            args,
        )
    };
    assert_eq!(read(json!({"seq":stale})).unwrap()["messages"], json!([]));
    let result = read(json!({"query":"needle"})).unwrap();
    let item = &result["messages"][0];
    assert_eq!(item["seq"], seq);
    assert_eq!(item["role"], "assistant");
    assert!(item["text"].as_str().unwrap().contains("NEEDLE"));
    let mut collected = String::new();
    loop {
        let result = read(json!({"seq":seq,"offset":collected.len()})).unwrap();
        assert!(result.to_string().len() <= TOOL_BYTES);
        let item = &result["messages"][0];
        collected.push_str(item["text"].as_str().unwrap());
        if item["nextOffset"].is_null() {
            break;
        }
        assert_eq!(item["nextOffset"], collected.len());
    }
    assert_eq!(collected, text);
    for args in [
        json!({"query":"x".repeat(257)}),
        json!({"before":0}),
        json!({"space":"other"}),
        json!({"seq":seq,"offset":1}),
        json!({"seq":seq,"query":"x"}),
        json!({"offset":5}),
    ] {
        assert!(read(args).is_err());
    }
    let hidden = super::super::history::read(
        &f.workspace,
        &f.key.space,
        (0, 0),
        u64::MAX,
        |_, _| false,
        json!({}),
    )
    .unwrap();
    assert_eq!(hidden["messages"], json!([]));
}
