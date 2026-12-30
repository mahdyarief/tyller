//! What a worker reads about splitting its own task into parts for other workers.

use super::Reach;

/// Where a worker stands below the Coordinator.
#[derive(Debug, Clone, Default)]
pub struct Split {
    /// 1 for a worker of the Coordinator.
    pub level: u32,
    /// How many levels this Space allows. Up to 1, only the Coordinator starts workers.
    pub levels: u32,
    /// The worker that split this part off, and its task.
    pub parent: Option<(String, u32)>,
    /// Parts that an earlier worker of this task left open.
    pub open: Vec<String>,
}

impl Split {
    fn may(&self) -> bool {
        self.levels > 1 && (1..self.levels).contains(&self.level)
    }

    /// Who gave the task and reads the reports.
    pub(super) fn giver(&self, space: &str) -> String {
        match &self.parent {
            Some((worker, task)) => format!(
                "The worker {worker} of the Space \"{space}\" gave you this task as a part of its \
                 own task #{task}, and checks your result. Your reports and your questions to the \
                 coordinator reach {worker} first."
            ),
            None => format!(
                "The Coordinator of the Space \"{space}\" gave you this task and checks your result."
            ),
        }
    }

    /// Whether it does all of the task itself.
    pub(super) fn rule(&self) -> String {
        let (level, levels) = (self.level, self.levels);
        if self.may() {
            return format!(
                "Do only this task. You are a worker on level {level} of {levels}, so you may \
                 start workers for parts of it, see HOW TO SPLIT. Start no other agents in any \
                 other way unless the task asks."
            );
        }
        let last = if levels > 1 {
            format!(" You are a worker on level {level} of {levels}, so you cannot start workers.")
        } else {
            String::new()
        };
        format!(
            "Do only this task, yourself, and start no other agents unless the task asks.{last} If \
             it should be split, ask the Coordinator with a question that names the parts: it \
             starts the workers."
        )
    }

    /// The section about parts, or nothing when it has none to start or to settle.
    pub(super) fn section(&self, commands: &str) -> String {
        if !self.may() && self.open.is_empty() {
            return String::new();
        }
        let open = if self.open.is_empty() {
            String::new()
        } else {
            format!(
                "- An earlier worker of this task left these parts open, and they are yours now: \
                 {}. Look at them before you start another.\n",
                self.open.join("; ")
            )
        };
        format!("=== HOW TO SPLIT ===\n{open}{commands}\n\n")
    }
}

/// The commands for parts. `agent` is the name of the worker's own agent.
pub fn commands(reach: Reach<'_>, agent: &str) -> String {
    let program = reach.program();
    let (start, wait, close, again, drop) = match reach {
        Reach::Tools(_) => (
            format!(
                "agent_spawn with name \"<short name>\", title \"<task>\", provider {agent:?}, \
                 brief \"<everything it needs>\", doneMeans \"<what you will check>\" and \
                 requestId \"<any new id>\""
            ),
            "agent_wait".to_owned(),
            "task_complete with its name and revision from agent_list".to_owned(),
            "agent_assign with its name and task".to_owned(),
            "task_update with task, revision, status \"canceled\" (or \"done\" if you did it \
             yourself) and note"
                .to_owned(),
        ),
        Reach::Cli(_) => (
            format!(
                "`{program} agent spawn --tab '<short name>' --title '<task>' --provider {agent} \
                 --brief '<everything it needs>' --done-means '<what you will check>' \
                 --request-id '<any new id>'`"
            ),
            format!("`{program} agent wait`"),
            format!(
                "`{program} task complete --tab '<name>' --revision <revision>`, with the \
                 revision from `{program} agent list`"
            ),
            format!("`{program} agent assign` with its name and task"),
            format!(
                "`{program} task update --task <number> --revision <revision> --status canceled --note \
                 '<why>'` (or done if you did it yourself)"
            ),
        ),
    };
    format!(
        "Split only work that is big enough and can be done at the same time: do small work \
         yourself. A worker sees nothing but its brief. It works in the folder of the Space or \
         in a worktree of its own, not in yours: its report names the place.\n\
         - Start a part: {start}. At most four workers are open in the Space and you are one of \
         them. If the owner has to approve it first, go on with your own part meanwhile.\n\
         - Wait: {wait}, again and again until every part has reported. Do not end your turn \
         before. If it ends all the same, Tyller types their reports here as your next message.\n\
         - Check each result yourself. Good: {close}. Not good: {again}. No longer needed: \
         {drop}.\n\
         - Tyller refuses your done report while a part is open. In your report, name the parts \
         and any that failed."
    )
}

#[cfg(test)]
mod tests {
    use super::super::brief::{reports, tests::*, Start, WorkerBrief};
    use super::*;

    fn at(level: u32, levels: u32) -> Split {
        Split {
            level,
            levels,
            parent: (level > 1).then(|| ("export".to_owned(), 7)),
            open: Vec::new(),
        }
    }

    /// The text for each level, to read and to compare.
    #[test]
    fn a_worker_reads_its_level_and_whether_it_may_split() {
        let path = "/opt/tyller-cli";
        for (name, way, split) in [
            ("level_1_of_4_tools", Reach::Tools(path), at(1, 4)),
            ("level_1_of_4_shell", Reach::Cli(Some(path)), at(1, 4)),
            ("level_2_of_4_tools", Reach::Tools(path), at(2, 4)),
            ("level_4_of_4_tools", Reach::Tools(path), at(4, 4)),
        ] {
            let base = brief();
            let text = WorkerBrief {
                reports: reports(way, false),
                parts: commands(way, "made-up"),
                start: Start {
                    split,
                    ..base.start.clone()
                },
                ..base
            }
            .render();
            let may = !name.starts_with("level_4");
            assert_eq!(text.contains("=== HOW TO SPLIT ==="), may, "{name}");
            assert_eq!(text.contains("you cannot start workers"), !may, "{name}");
            assert!(text.len() < 7000, "{name}: {}", text.len());
            kept(name, &text);
        }
    }

    #[test]
    fn off_reads_as_before_and_parts_that_were_left_are_named() {
        let text = |split: Split| {
            let base = brief();
            let start = Start {
                split,
                ..base.start.clone()
            };
            let parts = commands(Reach::Tools("t"), "made-up");
            WorkerBrief {
                start,
                parts,
                ..base
            }
            .render()
        };
        assert_eq!(text(at(1, 1)), brief().render());
        let mut left = at(1, 1);
        left.open = vec!["#9 Rows (waiting)".into()];
        assert!(text(left).contains("are yours now: #9 Rows (waiting)."));
    }
}
