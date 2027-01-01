//! What only the host takes out of a chat.
use super::*;
use crate::modules::agent_usage::Reply;

/// Export to a user-selected parent. Never expires live history.
pub fn archive(workspace: &Path, space: &SpaceKey, parent: &Path) -> Result<PathBuf, String> {
    let handle = connect(workspace, space)?;
    let writer = handle.lock()?;
    writer
        .disk
        .archive(parent, &writer.index)
        .map_err(|_| ERROR.into())
}

/// The tokens of every reply, as its header shows them. Never makes a chat.
pub fn spent(workspace: &Path, space: &SpaceKey) -> Result<Vec<Reply>, String> {
    if !directory(workspace, space)?
        .try_exists()
        .map_err(|_| ERROR)?
    {
        return Ok(vec![]);
    }
    Ok(connect(workspace, space)?.lock()?.index.spent.clone())
}

impl Index {
    pub(super) fn index_spent(&mut self, r: &ChatRecord) {
        let (Some(turn), ChatItem::Turn { stats: Some(s), .. }) = (&r.turn, &r.item) else {
            return;
        };
        let [input, output, cache_read, cache_write] = s.split();
        self.spent.push(Reply {
            at: r.timestamp_ms,
            // A turn that went on after a restart has two ends with their own tokens.
            key: format!("coordinator:{turn}:{}", r.seq),
            provider: r.engine.id().into(),
            model: r.model.clone().unwrap_or_default(),
            input,
            output,
            cache_read,
            cache_write,
        });
    }
}
