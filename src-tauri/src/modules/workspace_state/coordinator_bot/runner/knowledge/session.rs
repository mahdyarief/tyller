use super::*;
#[derive(Default)]
pub(in super::super) struct Session {
    pub(super) expected: String,
    pub(in super::super) include: bool,
    pub(in super::super) changed: bool,
    pub(in super::super) automatic: bool,
    pub(super) owner_text: String,
    pub(super) allowed: bool,
    pub(super) removed: std::collections::HashSet<String>,
}
impl std::ops::Deref for State {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.session
    }
}
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}
impl State {
    pub(in super::super) fn exchange(&mut self, other: &mut Session) {
        std::mem::swap(&mut self.session, other);
    }
}
