//! What sets one agent apart when it runs as a worker or as a Coordinator in a
//! terminal. Each agent declares it here once; the shared code asks the entry
//! and names no agent. Commands, brief and model flag stay with the settings.

pub(crate) struct Worker {
    /// Its id in the settings.
    pub id: &'static str,
    /// The person drives it: these commands of the settings start the first
    /// one directly. No account picker, wrapper, option or typed text.
    pub by_hand: Option<&'static [&'static str]>,
    /// It gets the memory of the Space when it starts, as it cannot ask for it.
    pub snapshot: bool,
    /// The Coordinator's saved model is meant for it.
    pub model: bool,
    /// Its Coordinator conversation can go on after it ended.
    pub resume: bool,
    /// A start makes it the Coordinator's saved agent.
    pub saved: bool,
    /// The tab of a past conversation opened again. None: it cannot be opened.
    pub past_title: Option<&'static str>,
}

/// Any other agent, also one the person added.
const PLAIN: Worker = Worker {
    id: "",
    by_hand: None,
    snapshot: false,
    model: true,
    resume: true,
    saved: true,
    past_title: None,
};

static WORKERS: &[Worker] = &[
    Worker {
        id: "claude",
        past_title: Some("Claude Code"),
        ..PLAIN
    },
    Worker {
        id: "codex",
        past_title: Some("Codex"),
        ..PLAIN
    },
    Worker {
        id: "freebuff",
        by_hand: Some(&["freebuff", "freebuff-auth run auto"]),
        snapshot: true,
        model: false,
        resume: false,
        saved: false,
        ..PLAIN
    },
    #[cfg(test)]
    fixture::WORKER,
];

pub(crate) fn worker(id: &str) -> &'static Worker {
    static OTHER: Worker = PLAIN;
    WORKERS.iter().find(|w| w.id == id).unwrap_or(&OTHER)
}

#[cfg(test)]
mod fixture;
