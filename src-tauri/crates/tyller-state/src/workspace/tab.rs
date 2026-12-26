//! One tab: its label, title and view.

use super::pane::TerminalTab;
use super::paths::is_markdown;
use super::{Tab, TabKind, WorkspaceError};

impl Tab {
    pub fn label(&self) -> &str {
        let TabKind::Terminal(terminal) = &self.kind else {
            return &self.title;
        };
        if let Some(custom_title) = terminal
            .custom_title
            .as_deref()
            .filter(|title| !title.is_empty())
        {
            return custom_title;
        }
        terminal
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.is_empty())
            .map_or(self.title.as_str(), |cwd| {
                cwd.rsplit(['/', '\\'])
                    .find(|part| !part.is_empty())
                    .unwrap_or("/")
            })
    }

    pub(super) fn is_preview(&self) -> bool {
        matches!(
            self.kind,
            TabKind::Editor { preview: true, .. } | TabKind::GitDiff { preview: true, .. }
        )
    }

    pub(super) fn pin(&mut self) {
        if let TabKind::Editor { preview, .. } | TabKind::GitDiff { preview, .. } = &mut self.kind {
            *preview = false;
        }
    }

    pub(super) fn set_markdown_view(&mut self, rendered: bool) -> Result<(), WorkspaceError> {
        match &self.kind {
            TabKind::Markdown {
                path,
                override_language,
            } if !rendered && is_markdown(path) => {
                self.kind = TabKind::Editor {
                    path: path.clone(),
                    dirty: false,
                    preview: false,
                    override_language: override_language.clone(),
                };
            }
            TabKind::Editor {
                path,
                dirty: false,
                override_language,
                ..
            } if rendered && is_markdown(path) => {
                self.kind = TabKind::Markdown {
                    path: path.clone(),
                    override_language: override_language.clone(),
                };
            }
            TabKind::Markdown { .. } | TabKind::Editor { .. } => {}
            _ => return Err(WorkspaceError::WrongTabKind),
        }
        Ok(())
    }
}

pub(crate) fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

pub(crate) fn title_from_url(url: &str) -> String {
    if url.is_empty() {
        return "preview".to_owned();
    }
    if let Ok(parsed) = url::Url::parse(url) {
        if let Some(host) = parsed.host_str() {
            return match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
        }
    }
    url.to_owned()
}

pub(crate) fn terminal_title(terminal: &TerminalTab) -> String {
    if terminal.private {
        return "private".to_owned();
    }
    if terminal.blocks {
        return "blocks".to_owned();
    }
    terminal
        .cwd
        .as_deref()
        .filter(|cwd| !cwd.is_empty())
        .map_or("shell", basename)
        .to_owned()
}
