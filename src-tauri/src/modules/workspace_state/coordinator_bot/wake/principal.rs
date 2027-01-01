//! Who a turn or a reminder acts for. The rights are checked again at every use.
use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Principal {
    Desktop(String),
    Device(String, u64),
}
impl Principal {
    pub(super) fn from(c: &Context) -> Self {
        Self::caller(&c.caller)
    }
    pub(super) fn caller(caller: &Caller) -> Self {
        match caller {
            Caller::Desktop(label) => Self::Desktop(label.clone()),
            Caller::Browser(scope) => Self::Device(scope.device_id.clone(), scope.grant_epoch),
        }
    }
    pub(super) fn context(&self, w: &Writer) -> Context {
        let caller = match self {
            Self::Desktop(label) => Caller::Desktop(label.clone()),
            Self::Device(id, epoch) => {
                Caller::Browser(crate::modules::web_remote::access::AccessScope {
                    device_id: id.clone(),
                    grant_epoch: *epoch,
                    space_ids: [w.space.id.clone()].into(),
                    tab: String::new(),
                    session_id: String::new(),
                    document_id: String::new(),
                })
            }
        };
        Context {
            workspace: w.workspace.clone(),
            space: w.space.clone(),
            activation: w.change.activation_epoch,
            caller,
        }
    }
}
