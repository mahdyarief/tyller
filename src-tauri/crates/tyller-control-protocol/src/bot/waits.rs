//! One passive wait in the current Space. No caller-supplied destination.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum WaitTrigger {
    TaskChanged,
    Pull,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitTask {
    pub request: String,
    pub task: u32,
    pub revision: u64,
    pub due: u64,
    pub trigger: WaitTrigger,
    #[cfg_attr(feature = "specta", specta(optional))]
    pub link: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct CancelWait {
    pub request: String,
    pub task: u32,
}

fn key(request: &str, task: u32) -> bool {
    task > 0
        && (1..=96).contains(&request.len())
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl WaitTask {
    pub fn valid(&self) -> bool {
        use crate::public::agents::links::{hash_of, is_link};
        key(&self.request, self.task)
            && self.due > 0
            && self.revision > 0
            && match (self.trigger, self.link.as_deref()) {
                (WaitTrigger::TaskChanged, None) => true,
                (WaitTrigger::Pull, Some(s)) => is_link(s) && hash_of(s).is_none(),
                _ => false,
            }
    }
}

impl CancelWait {
    pub fn valid(&self) -> bool {
        key(&self.request, self.task)
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Edit {
    Set(WaitTask),
    Cancel(CancelWait),
    List {},
}

pub fn parse(args: &serde_json::Value) -> Result<Edit, String> {
    match serde_json::from_value(args.clone()) {
        Ok(edit @ Edit::List {}) => Ok(edit),
        Ok(Edit::Cancel(c)) if c.valid() => Ok(Edit::Cancel(c)),
        Ok(Edit::Set(w)) if w.valid() => Ok(Edit::Set(w)),
        _ => Err("invalid_params: use {}, task and request to cancel, or add revision, due and trigger (link only for pull)".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_private_commands_and_typed_links() {
        let set =
            json!({"request":"a-1","task":1,"revision":1,"due":500,"trigger":"pull","link":"#12"});
        for args in [set.clone(), json!({}), json!({"task":1,"request":"abc"})] {
            assert!(super::super::validate_task("task_wait", args.clone()).is_ok());
            assert!(crate::public::agents::validate("task_wait", args).is_err());
        }
        for (field, value) in [
            ("space", json!("another")),
            ("trigger", json!("taskChanged")),
            ("link", json!("1234567")),
            ("link", json!("https://github.com/a/b/commit/1234567")),
            ("link", json!(null)),
            ("task", json!(0)),
            ("request", json!("a/b")),
            ("revision", json!(0)),
            ("due", json!(-1)),
        ] {
            let mut bad = set.clone();
            bad[field] = value;
            assert!(parse(&bad).is_err(), "{bad}");
        }
        assert!(parse(&json!({"task":1})).is_err());
    }
}
