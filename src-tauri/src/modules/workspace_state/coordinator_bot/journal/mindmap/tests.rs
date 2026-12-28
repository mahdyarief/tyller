use super::*;
use std::{fs as disk, os::unix::fs::symlink};

fn parse(title: &str, outline: &str) -> Result<Map, String> {
    Map::parse(Args {
        title: title.into(),
        outline: outline.into(),
    })
}

#[test]
fn limit_includes_title_and_counts_utf16_like_markmap() {
    assert!(parse("Plan", &"- node\n".repeat(499)).is_ok());
    assert!(parse("Plan", &"- node\n".repeat(500)).is_err());
    assert!(parse("Plan", &format!("- {}", "🌴".repeat(50_000))).is_err());
    assert!(parse("Plan", &format!("- {}", "x".repeat(99_989))).is_ok());
    assert!(parse("Plan", "- - - hidden nodes").is_err());
    for title in ["", "../secret", "a/b", "C:\\path", "a\nb"] {
        assert!(parse(title, "- one").is_err());
    }
    assert!(
        serde_json::from_value::<Args>(json!({"title":"x","outline":"- one","path":"a"})).is_err()
    );
}

#[test]
fn no_clobber_even_through_links() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().to_str().unwrap();
    let map = parse("Hemat Waktu!", "## Ideas\n- A\n  - B").unwrap();
    let name = save(root, &map).unwrap();
    assert_eq!(name, "hemat-waktu.mm.md");
    let path = d.path().join(name);
    disk::write(&path, "original").unwrap();
    symlink(&path, d.path().join("hemat-waktu-2.mm.md")).unwrap();
    assert_eq!(save(root, &map).unwrap(), "hemat-waktu-3.mm.md");
    assert_eq!(disk::read_to_string(path).unwrap(), "original");
    let link = d.path().join("alias");
    symlink(root, &link).unwrap();
    assert!(save(link.to_str().unwrap(), &map).is_err());
    assert_eq!(save("ssh://host", &map).unwrap_err(), FAILED);
}

#[test]
fn live_turn_records_one_openable_map_and_rejects_stale_keys() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace.json");
    let key = TurnKey {
        space: SpaceKey {
            id: "test".into(),
            root: dir.path().to_str().unwrap().into(),
        },
        turn: "first".into(),
        activation: 1,
        generation: 1,
    };
    let mut journal = open(&workspace, &key.space).unwrap();
    journal
        .accept(
            "request",
            "buatkan saya mindmap bagaimana cara menghemat waktu",
            &key,
            "you",
            ChatEngine::Kilo,
            None,
        )
        .unwrap();
    let draw = |key: &TurnKey| {
        create(
            &workspace,
            key,
            parse("Hemat waktu", "- Rencana\n  - Prioritas").unwrap(),
        )
    };
    assert!(draw(&key).is_err());
    journal
        .append(
            ChatRecord {
                version: 1,
                seq: 0,
                timestamp_ms: 0,
                revision: 0,
                turn: Some(key.turn.clone()),
                request: None,
                source: "host".into(),
                engine: ChatEngine::Kilo,
                model: None,
                item: ChatItem::Turn {
                    state: TurnState::Running,
                    reason: None,
                },
            },
            Durability::Sync,
        )
        .unwrap();
    assert!(draw(&TurnKey {
        generation: 2,
        ..key.clone()
    })
    .is_err());
    assert!(draw(&TurnKey {
        turn: "other".into(),
        ..key.clone()
    })
    .is_err());
    let (file, _) = draw(&key).unwrap();
    assert_eq!(file, "hemat-waktu.mm.md");
    assert!(draw(&key).is_err());
    assert_eq!(
        disk::read_to_string(dir.path().join(&file)).unwrap(),
        "# Hemat waktu\n\n- Rencana\n  - Prioritas\n"
    );
    drop(journal);
    let records = open(&workspace, &key.space)
        .unwrap()
        .page(None)
        .unwrap()
        .records;
    assert!(records
        .iter()
        .any(|r| matches!(&r.item,ChatItem::MindMap{file:f,..} if f==&file)));
}

#[test]
fn kilo_indented_tool_outline_becomes_markdown_without_a_duplicate_title() {
    let map = parse(
        "Hemat waktu",
        "Hemat waktu\n  Rencana\n    Prioritas\n  Fokus",
    )
    .unwrap();
    assert_eq!(
        map.document,
        "# Hemat waktu\n\n- Rencana\n  - Prioritas\n- Fokus\n"
    );
    assert!(parse("Hemat waktu", "Hemat waktu\nprose").is_err());
}
