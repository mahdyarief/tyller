//! Which old notes may go because a newer one says it, and a record of every
//! time some did. No note is ever written or reworded here, only taken away or
//! put back.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

const FILE: &str = "memory-tidy.json";
const RUNS: usize = 30;
const RECORD_BYTES: usize = 1024 * 1024;
const PAIRS: usize = 20;

/// Two saved lines. The newer one stays.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(in super::super) struct Pair {
    pub older: String,
    pub newer: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(in super::super) enum Why {
    Same,
    Replaced,
}

#[derive(Clone, Serialize, Deserialize)]
pub(in super::super) struct Run {
    pub id: String,
    pub at: u64,
    pub engine: ChatEngine,
    pub model: Option<String>,
    pub result: String,
    pub gone: Vec<(Pair, Why)>,
    pub undone: bool,
}

fn date(line: &str) -> Option<&str> {
    let text = line.trim().strip_prefix("- ").unwrap_or(line.trim());
    (fact(line).len() < text.len()).then(|| &text[..10])
}

/// A standing rule only goes when the owner says so.
fn rule(text: &str) -> bool {
    static RULE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:never|always|must|only|don['’]?t|do not|cannot|can['’]?t|may not|no longer|without|jangan|selalu|harus|wajib|hanya|dilarang|tidak boleh|tanpa)\b").unwrap()
    });
    RULE.is_match(text)
}

fn words(text: &str) -> HashSet<String> {
    let words = text.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|w| w.chars().count() > 3)
        .map(str::to_lowercase)
        .collect()
}

fn close(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    let both = a.intersection(b).count();
    both > 1 && both * 2 >= a.len().min(b.len())
}

pub(in super::super) fn alike(a: &str, b: &str) -> bool {
    close(&words(a), &words(b))
}

/// Pairs that share at least half of their words, newest first. Everything else
/// costs no model turn. Only dated notes from before `today` can be the older one.
pub(in super::super) fn pairs(text: &str, today: &str) -> Vec<Pair> {
    let notes: Vec<_> = text
        .lines()
        .filter_map(|line| Some((line, date(line)?, words(fact(line)))))
        .collect();
    let mut found = vec![];
    for (i, (older, day, own)) in notes.iter().enumerate() {
        if *day >= today || rule(fact(older)) {
            continue;
        }
        let newer = notes[..i]
            .iter()
            .find(|(_, later, other)| later >= day && close(own, other));
        if let Some((newer, ..)) = newer {
            found.push(Pair {
                older: (*older).into(),
                newer: (*newer).into(),
            });
        }
    }
    found.truncate(PAIRS);
    found
}

/// Takes away at most a quarter of the notes, and never one that another relied on.
pub(in super::super) fn retire(text: &str, picks: Vec<(Pair, Why)>) -> (String, Vec<(Pair, Why)>) {
    let mut lines: Vec<_> = text.lines().collect();
    let most = (lines.len() / 4).max(1);
    let mut gone: Vec<(Pair, Why)> = vec![];
    for (pair, why) in picks {
        let kept = gone.iter().any(|(g, _)| g.newer == pair.older);
        if gone.len() == most || kept || !lines.contains(&&*pair.newer) {
            continue;
        }
        if let Some(at) = lines.iter().position(|l| *l == pair.older) {
            lines.remove(at);
            gone.push((pair, why));
        }
    }
    (lines.join("\n"), gone)
}

/// The notes with everything back that a run took away.
pub(in super::super) fn restore(text: &str, run: &Run) -> String {
    let mut lines: Vec<_> = text.lines().collect();
    for (pair, _) in &run.gone {
        if !lines.iter().any(|l| fact(l) == fact(&pair.older)) {
            lines.push(&pair.older);
        }
    }
    lines.join("\n")
}

pub(in super::super) fn runs(dir: &Path) -> Result<Vec<Run>, String> {
    match read(&dir.join(FILE), RECORD_BYTES)? {
        Some(text) => serde_json::from_str(&text).map_err(|_| IO.into()),
        None => Ok(vec![]),
    }
}

/// Adds the run, or replaces it when it is known.
pub(in super::super) fn record(dir: &Path, run: Run) -> Result<(), String> {
    let mut all = runs(dir)?;
    match all.iter_mut().find(|r| r.id == run.id) {
        Some(known) => *known = run,
        None => all.push(run),
    }
    let from = all.len().saturating_sub(RUNS);
    let text = serde_json::to_string(&all[from..]).map_err(|_| IO)?;
    replace(&dir.join(FILE), &text)
}

/// Whether two lines are the same note, in any case and spacing.
pub(in super::super) fn same(a: &str, b: &str) -> bool {
    let plain = |line| {
        let words: Vec<_> = fact(line).split_whitespace().collect();
        let text = words.join(" ").to_lowercase();
        text.trim_end_matches(['.', '!', '?']).to_owned()
    };
    plain(a) == plain(b)
}

pub(in super::super) fn mentions(dir: &Path, note: &str) -> bool {
    let runs = runs(dir).unwrap_or_default();
    let mut gone = runs.iter().flat_map(|r| &r.gone);
    gone.any(|(p, _)| same(note, &p.older))
}

/// Takes forgotten notes out of every record, with the older notes that went
/// because of them: those said the same or an earlier version of it. Returns
/// all of them.
pub(in super::super) fn forget(
    dir: &Path,
    mut facts: BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    let file = dir.join(FILE);
    let Ok(mut all) = runs(dir) else {
        // Nobody can tell what a damaged record holds.
        disk::remove_file(file).map_err(|_| IO)?;
        return Ok(facts);
    };
    loop {
        let known = |line: &str| facts.iter().any(|f| same(f, line));
        let pairs = all.iter().flat_map(|r| &r.gone);
        let older = pairs.filter(|(p, _)| known(&p.newer) && !known(&p.older));
        let more: Vec<_> = older.map(|(p, _)| fact(&p.older).to_owned()).collect();
        if more.is_empty() {
            break;
        }
        facts.extend(more);
    }
    let mut recall = Recall::default();
    for note in &facts {
        recall.set(note, true);
    }
    let mut changed = false;
    for run in &mut all {
        let had = run.gone.len();
        run.gone.retain(|(p, _)| {
            let known = |line: &str| recall.redact(line) != line;
            !known(&p.older) && !known(&p.newer)
        });
        changed |= run.gone.len() < had;
    }
    if changed {
        replace(&file, &serde_json::to_string(&all).map_err(|_| IO)?)?;
    }
    Ok(facts)
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
