use super::KnownAgent;

/// Extensions of a Windows launcher shim or binary, or of a script `node` runs.
const LAUNCHER_EXTENSIONS: &[&str] = &[
    ".exe", ".cmd", ".bat", ".ps1", ".com", ".js", ".mjs", ".cjs",
];

/// Words that run the command after them.
const RUNNERS: &[&str] = &[
    "sudo",
    "env",
    "command",
    "exec",
    "nohup",
    "time",
    "npx",
    "bunx",
    "pnpx",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "node",
    "deno",
    "sh",
    "bash",
    "zsh",
    "fish",
    "python",
    "ruby",
    "perl",
    "php",
    "tsx",
    "ts-node",
    "uv",
    "uvx",
    "pipx",
    "cmd",
    "powershell",
    "pwsh",
    "winpty",
    "then",
    "do",
    "else",
    "!",
    "{",
];
/// Subcommands of those runners.
const RUNNER_VERBS: &[&str] = &["exec", "x", "dlx", "run"];

/// Programs people use for much else. An agent registered behind one of them
/// (`ssh box claude`) is not recognised, or every use of it would be that agent.
const NOT_OWN: &[&str] = &[
    "ssh", "mosh", "docker", "podman", "kubectl", "wsl", "git", "make", "just", "cargo", "go",
    "java", "poetry", "brew", "tmux", "screen", "cd", "source", ".", "eval", "xargs", "export",
    "set", "test", "[", "[[", "true", "echo", "printf", "sleep", "clear", "cat", "ls", "vi", "vim",
    "nvim", "nano", "code",
];
const SCRIPTS: &[&str] = &[
    ".js", ".mjs", ".cjs", ".ts", ".py", ".rb", ".pl", ".php", ".sh", ".ps1",
];

/// The first of a line's commands that `find` knows, each as its words.
pub(super) fn commands<T>(line: &str, find: impl Fn(&[String]) -> Option<T>) -> Option<T> {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut previous = ' ';
    for c in line.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '\'' | '"') => quote = Some(c),
            // `>&` and `>|` are redirections.
            None if matches!(c, ';' | '&' | '|' | '(' | ')') && previous != '>' => {
                words.push(std::mem::take(&mut word));
                if let Some(found) = find(&words) {
                    return Some(found);
                }
                words.clear();
            }
            None if c.is_whitespace() => words.push(std::mem::take(&mut word)),
            None => word.push(c),
        }
        previous = c;
    }
    words.push(word);
    find(&words)
}

/// The word that tells a registered command from others, and whether it is a
/// script that an interpreter runs.
pub(super) fn own_program(words: &[String]) -> Option<(String, bool)> {
    let mut rest = words.iter().map(String::as_str);
    let (word, runner) = program_word(&mut rest)?;
    let before = &words[..words.len() - rest.len() - 1];
    let ran = |names: &[&str]| {
        before
            .iter()
            .any(|w| names.contains(&program_name(w).as_str()))
    };
    let lower = word.to_ascii_lowercase();
    let script = runner && SCRIPTS.iter().any(|extension| lower.ends_with(extension));
    // `npm start` and `npm run dev` name a script of whatever project is open,
    // and in `sudo -u me x` the word after the option is not the program.
    if !script && ran(&["npm", "pnpm", "yarn", "bun"]) && !ran(&["exec", "x", "dlx"])
        || ran(&["sudo", "env"]) && before.iter().any(|w| w.starts_with('-'))
    {
        return None;
    }
    if script {
        return Some((word.to_owned(), true));
    }
    let base = program_name(word);
    let program = base.split('@').next().unwrap_or_default();
    let own = !program.is_empty() && !program.starts_with('-') && !NOT_OWN.contains(&program);
    own.then(|| (program.to_owned(), false))
}

/// The agent a typed command line starts: the program of one of its commands,
/// never a word that is only an argument (`cat codex`, `git commit -m claude`).
pub fn command_agent(line: &str, agents: &[KnownAgent]) -> Option<String> {
    commands(line, |words| {
        program_agent(words.iter().map(String::as_str), agents)
    })
}

/// The agent one command runs, from its words: the program itself, or what a
/// runner such as `npx` or `node` starts.
pub fn program_agent<'a>(
    mut words: impl Iterator<Item = &'a str>,
    agents: &[KnownAgent],
) -> Option<String> {
    let (word, runner) = program_word(&mut words)?;
    let base = program_name(word);
    let agent = agents
        .iter()
        .find(|agent| agent.runs(word, &base, runner))
        .or_else(|| agents.iter().find(|agent| agent.is_family_of(&base)))?;
    if agent.id == "freebuff" && !starts_freebuff(&base, words) {
        return None;
    }
    Some(agent.id.clone())
}

/// `freebuff-auth` also lists accounts and shows its own monitor; only its
/// `run` starts Freebuff. Asking for help or the version starts nothing.
fn starts_freebuff<'a>(base: &str, args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.filter(|arg| !arg.is_empty());
    (!base.starts_with("freebuff-auth") || args.next() == Some("run"))
        && !args.any(|arg| matches!(arg, "--help" | "-h" | "--version" | "-V"))
}

/// The word that names the program, and whether a runner starts it. `words`
/// is left at the program's arguments.
pub fn program_word<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<(&'a str, bool)> {
    let mut runner = false;
    for word in words {
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
        });
        if word.is_empty()
            || assignment
            || runner && word.starts_with('-')
            || runner && word.eq_ignore_ascii_case("/c")
        {
            continue;
        }
        let base = program_name(word);
        // `python3.12` too.
        let plain = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        if RUNNERS.contains(&base.as_str())
            || plain == "python"
            || runner && RUNNER_VERBS.contains(&base.as_str())
        {
            runner = true;
            continue;
        }
        return Some((word, runner));
    }
    None
}

/// The program's own name: no folder, no launcher extension, lower case.
pub fn program_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    strip_launcher_extension(base).to_ascii_lowercase()
}

fn strip_launcher_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for extension in LAUNCHER_EXTENSIONS {
        if lower.ends_with(extension) {
            return &name[..name.len() - extension.len()];
        }
    }
    name
}
