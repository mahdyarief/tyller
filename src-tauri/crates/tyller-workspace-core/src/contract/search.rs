use super::{join, Workspace};
use crate::grep::{GlobRequest, GrepPattern, GrepRequest};

pub(super) fn search_engines(ws: &dyn Workspace, root: &str) {
    let tree = join(root, "search");
    for dir in ["src", "skipped", ".hidden"] {
        ws.create_dir_all(&join(&tree, dir)).unwrap();
    }
    let files: [(&str, &[u8]); 6] = [
        ("src/a.rs", b"fn needle() {}\n"),
        ("src/b.txt", b"one\nneedle two\n"),
        ("src/bin.dat", b"\0needle\n"),
        ("skipped/c.txt", b"needle\n"),
        (".hidden/d.txt", b"needle\n"),
        // `.ignore` applies outside a git repository too.
        (".ignore", b"skipped/\n"),
    ];
    for (name, bytes) in files {
        ws.write_atomic(&join(&tree, name), bytes).unwrap();
    }

    let grep = |pattern: &str, globs: &[&str], max: Option<usize>, cancel: bool| {
        let request = GrepRequest {
            root: tree.clone(),
            pattern: GrepPattern::Regex {
                pattern: pattern.into(),
                case_insensitive: false,
            },
            globs: globs.iter().map(|g| g.to_string()).collect(),
            max_results: max,
        };
        ws.grep(&request, &move || cancel)
    };
    let rels = |hits: &[crate::grep::GrepHit]| {
        let mut rels: Vec<_> = hits.iter().map(|h| h.rel.clone()).collect();
        rels.sort();
        rels
    };

    let all = grep("needle", &[], None, false).expect("grep");
    assert_eq!(
        rels(&all.hits),
        ["src/a.rs", "src/b.txt"],
        "ignored, hidden and binary files are skipped"
    );
    assert!(!all.truncated && !all.cancelled);
    let two = all.hits.iter().find(|h| h.rel == "src/b.txt").unwrap();
    assert_eq!((two.line, two.text.as_str()), (2, "needle two"));
    assert!(
        two.path.ends_with("src/b.txt"),
        "hits carry a usable path: {}",
        two.path
    );

    assert_eq!(
        rels(&grep("needle", &["*.rs"], None, false).unwrap().hits),
        ["src/a.rs"]
    );
    let capped = grep("needle", &[], Some(1), false).unwrap();
    assert_eq!(capped.hits.len(), 1);
    assert!(capped.truncated, "a capped search says so");
    let stopped = grep("needle", &[], None, true).unwrap();
    assert!(stopped.cancelled && stopped.hits.is_empty());
    assert!(
        grep("", &[], None, false).is_err(),
        "an empty pattern is refused"
    );
    assert!(
        grep("(", &[], None, false).is_err(),
        "a bad regex is refused"
    );

    let literal = GrepRequest {
        root: tree.clone(),
        pattern: GrepPattern::Literal {
            text: "NEEDLE()".into(),
        },
        globs: Vec::new(),
        max_results: None,
    };
    assert!(
        ws.grep(&literal, &|| false).unwrap().hits.is_empty(),
        "a literal with capitals is case-sensitive and not a regex"
    );

    let globbed = ws
        .glob(&GlobRequest {
            root: tree.clone(),
            pattern: "**/*.txt".into(),
            max_results: None,
        })
        .expect("glob");
    let mut names: Vec<_> = globbed.hits.iter().map(|h| h.rel.as_str()).collect();
    names.sort();
    assert_eq!(names, ["src/b.txt"]);
    assert!(ws
        .glob(&GlobRequest {
            root: join(&tree, "nope"),
            pattern: "*".into(),
            max_results: None
        })
        .is_err());
}

pub(super) fn file_finder_walk(ws: &dyn Workspace, root: &str) {
    let tree = join(root, "walk");
    for dir in ["src/deep", "node_modules/pkg", "ignored", ".hidden"] {
        ws.create_dir_all(&join(&tree, dir)).unwrap();
    }
    for file in [
        "src/a.rs",
        "src/deep/b.rs",
        "node_modules/pkg/index.js",
        "ignored/x.txt",
        ".hidden/h.txt",
    ] {
        ws.write_atomic(&join(&tree, file), b"").unwrap();
    }
    ws.write_atomic(&join(&tree, ".ignore"), b"ignored/\n")
        .unwrap();

    let listed = |show_hidden: bool, max_depth: Option<usize>| {
        let index = ws
            .list_files(&tree, show_hidden, max_depth, &|| false)
            .expect("walk");
        assert!(!index.truncated);
        let mut entries: Vec<(String, bool)> = index
            .entries
            .iter()
            .map(|(rel, is_dir)| (rel.to_string(), is_dir))
            .collect();
        entries.sort();
        entries
    };
    let entry = |rel: &str, is_dir: bool| (rel.to_string(), is_dir);

    assert_eq!(
        listed(false, None),
        [
            entry("src", true),
            entry("src/a.rs", false),
            entry("src/deep", true),
            entry("src/deep/b.rs", false)
        ],
        "pruned, ignored and hidden entries are left out; directories are flagged"
    );
    assert!(
        listed(true, None).contains(&entry(".hidden/h.txt", false)),
        "show_hidden lists dot entries"
    );
    assert_eq!(
        listed(false, Some(1)),
        [entry("src", true)],
        "max_depth stops the walk"
    );
    assert!(
        ws.list_files(&tree, false, None, &|| true).is_none(),
        "a cancelled walk returns nothing"
    );
}
