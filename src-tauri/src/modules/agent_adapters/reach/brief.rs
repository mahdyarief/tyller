//! What a worker reads first: who it is, how it reports and what its task is.

use super::split::Split;
use super::{Reach, SERVER};

/// The task starts after this line, as the last part of the brief.
const TASK: &str = "=== TASK ===\n";
const LEAD: &str = "You are a worker in Tyller,";

/// What only the host knows about a worker, and the task it was given.
#[derive(Debug, Clone, Default)]
pub struct WorkerBrief {
    pub space: String,
    pub name: String,
    pub title: String,
    pub start: Start,
    /// How it reports, from [`reports`].
    pub reports: String,
    /// How it starts workers for parts of its task, from [`super::split::commands`].
    pub parts: String,
    pub text: String,
}

/// What is known only when the worker starts.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub task: Option<u32>,
    /// Which run of the task this is, from 1.
    pub run: usize,
    /// What the run before it reported, for a worker that did not see it.
    pub last: Option<String>,
    /// It goes on in the conversation of its earlier task.
    pub continues: bool,
    pub folder: Option<String>,
    /// Its own branch and the commit it starts from.
    pub branch: Option<(String, String)>,
    /// The other workers that work in this Space now.
    pub beside: Vec<String>,
    pub split: Split,
    pub verification: Option<String>,
}

impl Start {
    fn render(&self) -> String {
        let mut text = String::new();
        if let Some(folder) = &self.folder {
            let place = match &self.branch {
                Some((branch, base)) => format!(
                    "your own worktree, on branch {branch} from commit {}",
                    &base[..base.floor_char_boundary(10)]
                ),
                None => "a folder that others use too".to_owned(),
            };
            text.push_str(&format!("You work in: {folder} ({place})\n"));
        }
        if let Some(rule) = &self.verification {
            text.push_str(rule);
            text.push('\n');
        }
        if self.continues {
            text.push_str(
                "This goes on in your earlier conversation. The brief below replaces the one before.\n",
            );
        }
        if self.run > 1 {
            let run = self.run;
            text.push_str(&format!(
                "This is run {run} of this task, so look at what is already there first."
            ));
            if let Some(last) = &self.last {
                text.push_str(&format!(" The last report was: {last:?}"));
            }
            text.push('\n');
        }
        if !self.beside.is_empty() {
            text.push_str(&format!(
                "Other workers run in this Space now, each on its own task: {}. Leave their work \
                 and their changes alone.\n",
                self.beside.join("; ")
            ));
        }
        text
    }
}

impl WorkerBrief {
    pub fn render(&self) -> String {
        let number = self.start.task.map_or(String::new(), |n| format!("#{n} "));
        let split = &self.start.split;
        let parts = split.section(&self.parts);
        format!(
            "{LEAD} a workspace where several coding agents work at the same time. {}\n\
             Your task is: {number}{}\n\
             Your worker name is: {}\n\
             {}\n\
             The Coordinator cannot see this terminal: only what you report reaches it. {}\n\
             Unless the task says so, do not push, merge, publish or change anything outside your \
             folder. If a command or tool is refused, do not work around it: go on without it and \
             report it, or ask. Ask instead of guessing when a wrong guess would cost work.\n\n\
             {}\n\n{parts}{TASK}{}",
            split.giver(&self.space),
            self.title,
            self.name,
            self.start.render(),
            split.rule(),
            self.reports,
            own_text(&self.text)
        )
    }
}

/// The task in a brief that was already rendered, so it is never wrapped twice.
fn own_text(text: &str) -> &str {
    text.strip_prefix(LEAD)
        .and_then(|rest| rest.split_once(TASK))
        .map_or(text, |(_, task)| task)
}

/// The commands a worker reports with. `pasted`: a person hands the task over,
/// so the first call shows Tyller that it arrived.
pub fn reports(reach: Reach<'_>, pasted: bool) -> String {
    let program = reach.program();
    // Whole commands: a model that read a stand-in word ran that word.
    let (done, progress, question, failed, inbox, again, how) = match reach {
        Reach::Tools(_) => (
            "task_report with state \"done\", message \"<result>\", verified \"<how you checked \
             it>\", files \"<changed files, or none>\" and unchecked \"<what you did not check>\""
                .to_owned(),
            "task_report with message only".to_owned(),
            "task_report with state \"question\", recipient \"coordinator\" and message \
             \"<question>\""
                .to_owned(),
            "task_report with state \"failed\" and message \"<reason>\"".to_owned(),
            "task_inbox".to_owned(),
            "task_list".to_owned(),
            format!(
                "Use these tools of the MCP server {SERVER}. Without them, run the program \
                 {program} with: task report --message \"<text>\" [--state done|question|failed] \
                 [--verified \"<text>\"] [--files \"<text>\"] [--unchecked \"<text>\"] [--recipient \
                 coordinator|person] [--artifact <file>], and task inbox or task list."
            ),
        ),
        Reach::Cli(_) => {
            let report = format!("`{program} task report --message");
            (
                format!(
                    "{report} '<result>' --state done --verified '<how you checked it>' \
                     --files '<changed files, or none>' --unchecked '<what you did not check>'`"
                ),
                format!("{report} '<text>'`"),
                format!("{report} '<question>' --state question --recipient coordinator`"),
                format!("{report} '<reason>' --state failed`"),
                format!("`{program} task inbox`"),
                format!("`{program} task list`"),
                "Run these commands in your shell. Keep the single quotes: the shell then leaves \
                 backticks and $ in your text alone."
                    .to_owned(),
            )
        }
    };
    let first = if pasted {
        " Read it once before you start, so Tyller sees that you have the task."
    } else {
        ""
    };
    format!(
        "=== HOW TO REPORT ===\n\
         {how}\n\
         - Finished: {done}. Send it once, when you have checked what done means. The result is \
         three short sentences: what you did, what you found and what is left. Tyller refuses it \
         without how you checked it and the files. Finished work with bad \
         results, such as failing tests, is still done: name the problems.\n\
         - Progress in long work, only if useful: {progress}.\n\
         - A question that stops you: {question}. Use recipient person for a decision only a \
         person can make. Never ask in this terminal, nobody answers there. The answer comes in \
         your inbox.\n\
         - You cannot finish: {failed}.\n\
         - Your inbox: {inbox}. Read it before you report done.{first}\n\
         - You lost track of the task: {again} gives you this brief again.\n\
         Write short reports in the language of the task. \
         A result file in the workspace folder goes along as artifact. If the work only waits for \
         CI or a review, report done and say what is pending.\n\n\
         === AFTER YOU REPORT DONE ===\n\
         End your turn and stay at the prompt; do not exit. Start no other work and do not poll. \
         More work arrives as a new brief like this one. A direct request from the person in this terminal \
         comes first."
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) fn brief() -> WorkerBrief {
        WorkerBrief {
            space: "Shop".into(),
            name: "api".into(),
            title: "Fix the login".into(),
            start: Start {
                task: Some(12),
                run: 2,
                last: Some("Half done".into()),
                folder: Some("/work/api".into()),
                branch: Some(("tyller/api".into(), "0123456789abcdef".into())),
                beside: vec!["web (claude, #13 Header)".into(), "docs (codex)".into()],
                ..Start::default()
            },
            reports: reports(Reach::Cli(Some("/opt/tyller cli")), false),
            parts: String::new(),
            text: "Folder: api\n\nDone means: tests pass".into(),
        }
    }

    #[test]
    fn a_worker_reads_who_it_is_how_to_report_and_its_task_in_that_order() {
        let text = brief().render();
        let mut at = 0;
        for part in [
            "You are a worker in Tyller,",
            "Coordinator of the Space \"Shop\"",
            "Your task is: #12 Fix the login\n",
            "Your worker name is: api\n",
            "You work in: /work/api (your own worktree, on branch tyller/api from commit 0123456789)",
            "This is run 2 of this task",
            "The last report was: \"Half done\"",
            "web (claude, #13 Header); docs (codex)",
            "cannot see this terminal",
            "Do only this task",
            "do not push, merge, publish",
            "=== HOW TO REPORT ===",
            "--state done --verified ",
            "--state question --recipient coordinator`",
            "--state failed`",
            "task inbox`",
            "task list` gives you this brief again",
            "=== AFTER YOU REPORT DONE ===",
            "=== TASK ===\nFolder: api\n\nDone means: tests pass",
        ] {
            let found = text[at..].find(part);
            at += found.unwrap_or_else(|| panic!("{part} is missing or too early: {text}"));
        }
        assert!(text.len() < 4000, "{}", text.len());
    }

    /// Compares with the kept text. `UPDATE_BRIEF=1` writes it again.
    pub(in super::super) fn kept(name: &str, text: &str) {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/modules/agent_adapters/reach/snapshots")
            .join(format!("{name}.txt"));
        if std::env::var_os("UPDATE_BRIEF").is_some() {
            std::fs::write(&file, text).unwrap();
        }
        let kept = std::fs::read_to_string(&file)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(text, kept, "{name}");
    }

    /// The whole text for each way to report, to read and to compare.
    #[test]
    fn the_whole_brief_of_each_way_to_report() {
        let path = "/opt/tyller-cli";
        for (name, way, pasted) in [
            ("tools", Reach::Tools(path), false),
            ("shell", Reach::Cli(Some(path)), false),
            ("by_hand", Reach::Cli(Some(path)), true),
        ] {
            let text = WorkerBrief {
                reports: reports(way, pasted),
                ..brief()
            }
            .render();
            kept(name, &text);
        }
    }

    #[test]
    fn facts_the_host_does_not_have_are_left_out() {
        let text = WorkerBrief {
            start: Start::default(),
            ..brief()
        }
        .render();
        assert!(text.contains("Your task is: Fix the login\n"));
        for absent in [
            "Other workers",
            "You work in",
            "run ",
            "earlier conversation",
        ] {
            let head = text.split("The Coordinator cannot").next().unwrap();
            assert!(!head.contains(absent), "{absent}");
        }
    }

    #[test]
    fn a_follow_up_says_that_it_goes_on_and_a_shared_folder_is_named() {
        let start = Start {
            continues: true,
            folder: Some("/work".into()),
            ..Start::default()
        };
        let text = start.render();
        assert!(text.contains("/work (a folder that others use too)"));
        assert!(text.contains("goes on in your earlier conversation"));
    }

    #[test]
    fn a_rendered_brief_is_not_wrapped_twice() {
        let once = brief().render();
        let twice = WorkerBrief {
            text: once.clone(),
            ..brief()
        };
        assert_eq!(twice.render(), once);
    }

    #[test]
    fn each_way_names_its_own_commands_and_the_exact_program() {
        let path = "/opt/tyller cli";
        let tools = reports(Reach::Tools(path), false);
        for part in [
            "task_report",
            "task_inbox",
            "task_list",
            "verified",
            SERVER,
            "\"/opt/tyller cli\"",
        ] {
            assert!(tools.contains(part), "{part}: {tools}");
        }
        let cli = reports(Reach::Cli(Some(path)), false);
        assert!(!cli.contains("task_report") && !cli.contains("`tyller"));
        assert_eq!(cli.matches("`\"/opt/tyller cli\" task ").count(), 6);
        assert!(reports(Reach::Cli(None), false).contains("`tyller task report --message"));
        assert!(!cli.contains("before you start"));
        assert!(reports(Reach::Cli(None), true).contains("Read it once before you start"));
    }
}
