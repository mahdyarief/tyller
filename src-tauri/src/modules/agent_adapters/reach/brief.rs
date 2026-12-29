//! What a worker reads first: who it is, how it reports and what its task is.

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
    pub task: Option<u32>,
    /// The other workers that work in this Space now.
    pub beside: Vec<String>,
    /// How it reports, from [`reports`].
    pub reports: String,
    pub text: String,
}

impl WorkerBrief {
    pub fn render(&self) -> String {
        let number = self.task.map_or(String::new(), |n| format!("#{n} "));
        let beside = if self.beside.is_empty() {
            String::new()
        } else {
            format!(
                "Other workers run in this Space now, each on its own task: {}. Leave their work \
                 and their changes alone.\n",
                self.beside.join("; ")
            )
        };
        format!(
            "{LEAD} a workspace where several coding agents work at the same time. The \
             Coordinator of the Space \"{}\" gave you this task and checks your result.\n\
             Your task is: {number}{}\n\
             Your worker name is: {}\n\
             {beside}\n\
             The Coordinator cannot see this terminal: only what you report reaches it. Do only \
             this task, yourself, and start no other agents unless the task asks. Stay within the \
             actions the task allows.\n\n\
             {}\n\n{TASK}{}",
            self.space,
            self.title,
            self.name,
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
    let (done, progress, question, failed, inbox, how) = match reach {
        Reach::Tools(_) => (
            "task_report with state \"done\" and message \"<result>\"".to_owned(),
            "task_report with message only".to_owned(),
            "task_report with state \"question\", recipient \"coordinator\" and message \
             \"<question>\""
                .to_owned(),
            "task_report with state \"failed\" and message \"<reason>\"".to_owned(),
            "task_inbox".to_owned(),
            format!(
                "Use these tools of the MCP server {SERVER}. Without them, run the program \
                 {program} with: task report --message \"<text>\" [--state done|question|failed] \
                 [--recipient coordinator|person] [--artifact <file>], and task inbox."
            ),
        ),
        Reach::Cli(_) => {
            let report = format!("`{program} task report --message");
            (
                format!("{report} \"<result>\" --state done`"),
                format!("{report} \"<text>\"`"),
                format!("{report} \"<question>\" --state question --recipient coordinator`"),
                format!("{report} \"<reason>\" --state failed`"),
                format!("`{program} task inbox`"),
                "Run these commands in your shell.".to_owned(),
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
         - Finished: {done}. Send it once, when you have checked what done means. Say in three \
         short sentences what you did, what you found and what is left. Finished work with bad \
         results, such as failing tests, is still done: name the problems.\n\
         - Progress in long work, only if useful: {progress}.\n\
         - A question that stops you: {question}. Use recipient person for a decision only a \
         person can make. Never ask in this terminal, nobody answers there. The answer comes in \
         your inbox.\n\
         - You cannot finish: {failed}.\n\
         - Your inbox: {inbox}. Read it before you report done.{first}\n\
         A result file in the workspace folder goes along as artifact. If the work only waits for \
         CI or a review, report done and say what is pending.\n\n\
         === AFTER YOU REPORT DONE ===\n\
         End your turn and stay at the prompt. Start no other work and do not poll. More work \
         arrives as a new brief like this one. A direct request from the person in this terminal \
         comes first."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brief() -> WorkerBrief {
        WorkerBrief {
            space: "Shop".into(),
            name: "api".into(),
            title: "Fix the login".into(),
            task: Some(12),
            beside: vec!["web (claude, #13 Header)".into(), "docs (codex)".into()],
            reports: reports(Reach::Cli(Some("/opt/tyller cli")), false),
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
            "web (claude, #13 Header); docs (codex)",
            "cannot see this terminal",
            "Do only this task",
            "=== HOW TO REPORT ===",
            "--state done`",
            "--state question --recipient coordinator`",
            "--state failed`",
            "task inbox`",
            "=== AFTER YOU REPORT DONE ===",
            "=== TASK ===\nFolder: api\n\nDone means: tests pass",
        ] {
            let found = text[at..].find(part);
            at += found.unwrap_or_else(|| panic!("{part} is missing or too early: {text}"));
        }
        assert!(text.len() < 3000, "{}", text.len());
    }

    #[test]
    fn facts_the_host_does_not_have_are_left_out() {
        let text = WorkerBrief {
            task: None,
            beside: vec![],
            ..brief()
        }
        .render();
        assert!(text.contains("Your task is: Fix the login\n"));
        assert!(!text.contains("Other workers"));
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
        for part in ["task_report", "task_inbox", SERVER, "\"/opt/tyller cli\""] {
            assert!(tools.contains(part), "{part}: {tools}");
        }
        let cli = reports(Reach::Cli(Some(path)), false);
        assert!(!cli.contains("task_report") && !cli.contains("`tyller"));
        assert_eq!(cli.matches("`\"/opt/tyller cli\" task ").count(), 5);
        assert!(reports(Reach::Cli(None), false).contains("`tyller task report --message"));
        assert!(!cli.contains("before you start"));
        assert!(reports(Reach::Cli(None), true).contains("Read it once before you start"));
    }
}
