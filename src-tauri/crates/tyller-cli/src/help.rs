//! The commands and their exact forms, for `help` and for refusals.

const FORMS: &[&str] = &[
    "agent list",
    "agent spawn --tab <name> --provider <agent> --brief \"<text>\" --request-id <id> [--title \"<title>\"] [--task <n>] [--done-means \"<criteria>\"] [--placement worktree|shared] [--target <branch>] [--model <model>] [--new-worker]",
    "agent assign --tab <name> --brief \"<text>\" --request-id <id> [--title \"<title>\"] [--task <n>] [--done-means \"<criteria>\"] [--placement worktree|shared] [--target <branch>]",
    "agent wait [--since <cursor>] [--seconds <1-600>]",
    "agent status --tab <name>",
    "agent stop --tab <name> --request-id <id>",
    "task list",
    "task create --title \"<title>\" --request-id <id> [--note \"<note>\"] [--done-means \"<criteria>\"]",
    "task create --tab <name> --brief \"<text>\" --request-id <id> [--title \"<title>\"]",
    "task update --task <n> --revision <n> [--status planned|in_progress|waiting|needs_you|done|canceled] [--note \"<note>\"] [--title \"<title>\"] [--done-means \"<criteria>\"] [--links <JSON-array>]",
    "task complete --tab <name> --revision <n>",
    "task report --message \"<text>\" [--artifact <file>] [--state progress|question|done|failed] [--verified \"<checks>\"] [--files \"<files-or-none>\"] [--unchecked \"<not-checked>\"]",
    "task inbox",
    "task send --id <run> [--question-revision <n>] --message \"<text>\" --request-id <id>",
    "task artifact --id <run> --message \"<text>\" --request-id <id> --artifact <file>",
    "context [--json]",
    "terminals [--json]",
    "selection [--json]",
    "notify \"<text>\"",
    "layout split <tab> | focus <tab> | resize <percent> | restore",
    "open <file> [--line <n>] [--no-focus] [--json]",
    "open-file <file> [--line <n>] [--focus] [--json]",
    "diff <file> [--staged] [--focus] [--json]",
    "preview <file> [--mode preview|split] [--beside] [--focus] [--json]",
    "diagnostics <file> [--offset <n> --revision <n>] [--json]",
    "ping [--json]",
    "capabilities [--json]",
    "identify [--json]",
    "remote inventory [--json]",
    "remote assign --device <id> --epoch <n> (--space <id> ... | --clear) [--json]",
    "mcp",
    "hook <agent> <event>",
];

/// More to know about a command than its form.
const NOTES: &[(&str, &str)] = &[
    ("agent spawn", "Answers worker_free while a worker of that agent is free; --new-worker starts another one."),
    ("task update", "For waiting, add a short note about what the coordinator should do. Empty --done-means clears the criteria. --links adds commits (hash) and pull requests (#12), or their addresses."),
    ("task report", "A done report needs --verified and --files. Combined checks also need --review-result passed|failed|unchecked for reviews or --passed <n> --total <n> for tests. The artifact file must be in the workspace folder. Questions take --recipient coordinator|person, --choices <JSON-array> and --suggested-index <zero-based>."),
    ("mcp", "An MCP server on standard input and output."),
    ("hook", "For agent hooks; reads JSON on standard input."),
];

/// The forms of `command`, such as `agent spawn`, or of its whole group.
pub(super) fn forms(command: &str) -> impl Iterator<Item = &'static str> + '_ {
    FORMS.iter().copied().filter(move |form| {
        form.strip_prefix(command)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    })
}

/// What `help <command>` prints, or everything for an unknown one.
pub(super) fn text(command: &str) -> String {
    let known: Vec<_> = forms(command).collect();
    let all = known.is_empty();
    let mut out = String::from(if all {
        "Tyller command line interface\n\n"
    } else {
        ""
    });
    out.push_str("Usage:\n");
    if all {
        out.push_str("  tyller <file> [--line <n>] [--no-focus] [--json]\n");
    }
    for form in if all { FORMS.to_vec() } else { known } {
        out.push_str(&format!("  tyller {form}\n"));
    }
    if all {
        out.push_str("  tyller help <command>\n  tyller --version\n");
    }
    for (name, note) in NOTES.iter().filter(|(name, _)| *name == command) {
        out.push_str(&format!("{name}: {note}\n"));
    }
    if all || command == "preview" {
        out.push('\n');
        out.push_str(crate::PREVIEW_GUIDE);
        out.push('\n');
    }
    if all {
        out.push_str("\nThe app must be running. Commands launched in a Tyller pane target that pane's space.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_and_preview_help_explain_mind_maps_and_diagrams() {
        for command in ["", "preview"] {
            let help = text(command);
            assert!(help.contains("<name>.mm.md"));
            assert!(help.contains("<name>.mmd"));
            assert!(help.contains("tyller preview <file>"));
        }
    }

    #[test]
    fn help_for_one_command_is_short_and_the_rest_is_complete() {
        assert_eq!(
            text("agent stop"),
            "Usage:\n  tyller agent stop --tab <name> --request-id <id>\n"
        );
        assert_eq!(text("agent spawn").lines().count(), 3);
        assert_eq!(text("task").lines().count(), 10);
        assert!(!text("open").contains("open-file"));
        let all = text("");
        assert!(FORMS.iter().all(|form| all.contains(form)));
        assert_eq!(text("no such command"), all);
    }
}
