use super::{
    acp, claude,
    codex::{self, launcher::Bridge},
    engine::{Request, Stream},
    ChatEngine,
};
use crate::modules::lsp;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const ERROR: &str = "engine_unavailable";
pub(super) fn binary(engine: ChatEngine) -> Option<PathBuf> {
    let name = if engine == ChatEngine::Antigravity {
        "agy"
    } else {
        engine.id()
    };
    lsp::resolve_binary_in(name, lsp::cached_path()).filter(|p| p.is_absolute())
}

pub(super) fn command(program: &Path, root: &Path, socket: Option<PathBuf>) -> Command {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.args(["-I", "-c", include_str!("supervise.py")])
        .arg(std::process::id().to_string())
        .arg(socket.unwrap_or_default())
        .arg(program)
        .current_dir(root)
        .env("PWD", root);
    if let Some(path) = lsp::cached_path() {
        cmd.env("PATH", path);
    }
    cmd
}

pub(super) fn start(engine: ChatEngine, r: Request) -> Result<Box<dyn Stream>, String> {
    let binary = binary(engine).ok_or(ERROR)?;
    let root = Path::new(&r.key.space.root);
    let dir = tempfile::tempdir().map_err(|_| ERROR)?;
    let mut bridge = r
        .bridge
        .map(|proof| proof.launch(r.app.as_ref().ok_or(ERROR)?).map(Bridge))
        .transpose()?;
    let mut cmd = command(
        &binary,
        root,
        bridge.as_ref().map(|_| dir.path().join("pipe")),
    );
    if let Some(b) = &mut bridge {
        let script = dir.path().join("tyller-bridge");
        std::fs::write(&script, include_bytes!("bridge.py")).map_err(|_| ERROR)?;
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| ERROR)?;
        b.attach(&mut cmd)?;
    }
    match engine {
        ChatEngine::Codex => {
            cmd.arg("app-server");
            let chat_only = bridge.is_none();
            let mut io = codex::process::Transport::owned(cmd)?;
            io.bridge = Some((bridge, dir));
            Ok(Box::new(codex::protocol::Session::open(
                io, chat_only, r.model, r.context, r.input,
            )?))
        }
        ChatEngine::Claude | ChatEngine::OpenClaude => claude::process::full(
            cmd,
            dir,
            bridge,
            r.model,
            r.context,
            r.input,
            engine == ChatEngine::OpenClaude,
        ),
        _ => acp::full(engine, cmd, dir, bridge, r.model, r.context, r.input),
    }
}

pub(super) fn supervised(cmd: &Command) -> bool {
    cmd.get_args().nth(2) == Some(std::ffi::OsStr::new(include_str!("supervise.py")))
}

pub(super) fn discover(engine: ChatEngine) -> Result<Vec<super::ChatModel>, String> {
    probe(engine, None)
}
pub(super) fn probe(
    engine: ChatEngine,
    model: Option<&str>,
) -> Result<Vec<super::ChatModel>, String> {
    let dir = tempfile::tempdir().map_err(|_| ERROR)?;
    let cmd = command(&binary(engine).ok_or(ERROR)?, dir.path(), None);
    if matches!(
        engine,
        ChatEngine::Codex | ChatEngine::Claude | ChatEngine::OpenClaude
    ) {
        (engine.entry().ok_or(ERROR)?.discover)(cmd)
    } else {
        acp::probe(engine, cmd, model.map(str::to_string), true)
    }
}

#[cfg(test)]
mod prompt_tests;
#[cfg(test)]
mod tests;
