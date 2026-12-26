//! The lease of one live PTY: which window views it, with which token and
//! epoch. A new view takes the lease; the previous view's writes, resizes and
//! closes are refused from then on. This module performs no I/O.

use std::sync::Arc;

pub type LeaseEpoch = u64;
pub type AttachToken = u64;

#[derive(Clone, Debug)]
pub struct Attachment {
    host: Arc<str>,
    token: AttachToken,
    epoch: LeaseEpoch,
}

impl Attachment {
    pub fn new(host: Arc<str>, token: AttachToken) -> Self {
        Self {
            host,
            token,
            epoch: 0,
        }
    }

    /// A window starts showing this terminal: it takes the lease (a fresh
    /// token, the next epoch), so the previous view's writes and resizes are
    /// refused from now on.
    pub fn view(&self, to: Arc<str>, token: AttachToken) -> Attachment {
        Attachment {
            host: to,
            token,
            epoch: self.epoch + 1,
        }
    }

    pub fn host(&self) -> Arc<str> {
        self.host.clone()
    }

    pub fn token(&self) -> AttachToken {
        self.token
    }

    pub fn epoch(&self) -> LeaseEpoch {
        self.epoch
    }

    /// Whether a close may end this terminal. `label` is the closing window
    /// (`None` for the monitor, which closes tabs from outside any window): a
    /// window that no longer holds the terminal must not end the shell
    /// another view shows.
    pub fn closable_by(&self, label: Option<&str>) -> bool {
        label.is_none_or(|label| &*self.host == label)
    }

    /// True only for the one host holding the current token and epoch.
    pub fn authorizes(&self, host: &str, token: AttachToken, epoch: LeaseEpoch) -> bool {
        &*self.host == host && self.token == token && self.epoch == epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Attachment {
        Attachment::new(Arc::from("main"), 11)
    }

    #[test]
    fn a_view_takes_the_lease_from_the_previous_view() {
        let viewed = source().view(Arc::from("space-a"), 12);
        assert!(viewed.authorizes("space-a", 12, 1));
        assert!(
            !viewed.authorizes("main", 11, 0),
            "the old view lost its lease"
        );
        // The same label viewing again (a reload) gets a newer lease.
        let again = viewed.view(Arc::from("space-a"), 13);
        assert!(again.authorizes("space-a", 13, 2));
        assert!(!again.authorizes("space-a", 12, 1));
    }

    #[test]
    fn only_the_current_view_may_type_resize_or_close() {
        let viewed = source().view(Arc::from("space-a"), 12);
        // Keystrokes and resizes are checked with `authorizes`.
        assert!(viewed.authorizes("space-a", 12, 1));
        assert!(!viewed.authorizes("main", 11, 0));
        // A window that lost the terminal tidies up its pane: that close must
        // not end the shell the new view shows.
        assert!(viewed.closable_by(Some("space-a")));
        assert!(!viewed.closable_by(Some("main")));
        // The monitor closes a tab from outside any window.
        assert!(viewed.closable_by(None));
    }

    #[test]
    fn stale_token_or_epoch_is_refused() {
        let origin = source();
        assert!(origin.authorizes("main", 11, 0));
        assert!(!origin.authorizes("main", 12, 0));
        assert!(!origin.authorizes("main", 11, 1));
    }
}
