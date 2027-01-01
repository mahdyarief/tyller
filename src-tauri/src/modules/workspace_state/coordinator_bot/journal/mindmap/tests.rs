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
    // Spaces store a canonical root. On macOS the temporary folder is behind a link.
    let base = d.path().canonicalize().unwrap();
    let root = base.to_str().unwrap();
    let map = parse("Hemat Waktu!", "## Ideas\n- A\n  - B").unwrap();
    let name = save(root, &map).unwrap();
    assert_eq!(name, "hemat-waktu.mm.md");
    let path = base.join(name);
    disk::write(&path, "original").unwrap();
    symlink(&path, base.join("hemat-waktu-2.mm.md")).unwrap();
    assert_eq!(save(root, &map).unwrap(), "hemat-waktu-3.mm.md");
    assert_eq!(disk::read_to_string(path).unwrap(), "original");
    let link = base.join("alias");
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
            root: dir.path().canonicalize().unwrap().to_str().unwrap().into(),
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
                    context: None,
                    stats: None,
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
        "# Hemat waktu\n\n- Prioritas\n"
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

fn expect(input: &str, body: &str) {
    assert_eq!(
        parse("Plan", input).unwrap().document,
        format!("# Plan\n\n{body}\n")
    );
}

#[test]
fn single_fence_with_or_without_language() {
    for language in ["", "markdown"] {
        expect(&format!("\n```{language}\n- A\n- B\n```\n"), "- A\n- B");
    }
    for invalid in [
        "```\n- A",
        "```\n- A\n```\n```\n- B\n```",
        "A paragraph",
        "- A\nMore prose",
    ] {
        assert!(parse("Plan", invalid).is_err());
    }
}

#[test]
fn numbered_items_are_bullets() {
    expect("1. A\n  1) B\n2) C", "- A\n  - B\n- C");
    assert!(parse("Plan", "1. 2) B").is_err());
}

#[test]
fn tabs_are_one_level() {
    expect("- A\n\t- B\n\t\t- C\n- D", "- A\n  - B\n    - C\n- D");
}

#[test]
fn ignore_horizontal_rules() {
    expect("---\n- A\n --- \n- B\n---", "- A\n- B");
    assert!(parse("Plan", "---").is_err());
}

#[test]
fn strip_task_markers() {
    expect("- [ ] A\n* [x] B\n+ [X] C", "- A\n- B\n- C");
    assert!(parse("Plan", "- [x] - hidden").is_err());
}

#[test]
fn promote_only_children_of_a_single_wrapper() {
    expect("- Parent\n  - A\n    - B\n  - C", "- A\n  - B\n- C");
    expect("## Parent\n### A\n#### B\n### C", "## A\n### B\n## C");
    expect("Plan\n  Parent\n    A\n      B\n    C", "- A\n  - B\n- C");
    expect("- Leaf", "- Leaf");
    expect("## Leaf", "## Leaf");
    expect("Plan\n  Leaf", "- Leaf");
    expect("## A\n- B\n## C", "## A\n- B\n## C");
    assert!(parse("Plan", &format!("- Parent\n{}", "  - A\n".repeat(499))).is_err());
}
