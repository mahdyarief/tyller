use super::*;
use crate::modules::workspace_state::task_list::Entry;

/// The history of one task, the oldest entry first.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskActivity {
    pub task: u32,
    pub entries: Vec<Entry>,
    /// What came before was not recorded, or is not kept any more.
    pub earlier: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub sources: Vec<TaskMessageSource>,
}

/// An address in the Space journal, never a copy of the image or its contents.
#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskMessageSource {
    pub entry: u32,
    pub turn: String,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    Full,
    WithoutNotes,
    Empty,
    EmptyWithoutMemory,
}

#[derive(Clone, Debug, Default, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskAnswer {
    pub task: u32,
    pub revision: u64,
    pub text: String,
    pub close: bool,
    #[specta(optional)]
    pub part: Option<QuestionAnswer>,
    /// Only the explicit start button sends the plan question's revision.
    #[specta(optional)]
    pub approve_plan_revision: Option<u64>,
    #[serde(default)]
    #[specta(optional)]
    pub images: Vec<String>,
    #[specta(optional)]
    pub choice_revision: Option<u64>,
}

/// What the owner says on an open task. It is no answer and no decision.
#[derive(Clone, Debug, Default, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TaskComment {
    pub task: u32,
    pub generation: u64,
    /// Chosen by the sender. A second try with it is no second comment.
    pub request: String,
    pub text: String,
    #[serde(default)]
    #[specta(optional)]
    pub images: Vec<String>,
    #[specta(optional)]
    pub choice_revision: Option<u64>,
}

/// One row only. A grouped answer never doubles as a legacy answer or an approval.
#[derive(Clone, Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionAnswer {
    #[specta(optional)]
    pub generation: Option<u64>,
    pub id: String,
    pub revision: u64,
    pub selected: Vec<String>,
    #[specta(optional)]
    pub text: Option<String>,
}

impl TaskAnswer {
    pub fn valid_part(&self) -> bool {
        let Some(part) = &self.part else { return false };
        self.task > 0
            && self.revision >= part.revision
            && part.revision > 0
            && self.text.is_empty()
            && !self.close
            && self.approve_plan_revision.is_none()
            && self.choice_revision.is_none()
            && self.images.is_empty()
            && (1..=32).contains(&part.id.len())
            && part.selected.len() <= 4
            && part
                .selected
                .iter()
                .all(|s| !s.is_empty() && s.chars().count() <= 80)
            && match &part.text {
                Some(s) => {
                    part.selected.is_empty()
                        && s.len() <= 2048
                        && !s.trim().is_empty()
                        && !s
                            .chars()
                            .any(tyller_control_protocol::public::agents::forbidden)
                }
                None => !part.selected.is_empty(),
            }
    }
}

#[cfg(test)]
mod tests {
    use crate::modules::workspace_state::coordinator_bot::{
        permitted, validate, ChatRequest, OrchestrationGrant,
    };
    use serde_json::json;

    #[test]
    fn grouped_wire_needs_assign_and_view_and_rejects_combined_actions() {
        let message = json!({"spaceId":"s","activationEpoch":1,"action":{
            "kind":"answerTask","task":1,"revision":3,"text":"","close":false,
            "part":{"id":"format","revision":2,"selected":["CSV"]}
        }});
        let req: ChatRequest = serde_json::from_value(message.clone()).unwrap();
        validate(&req).unwrap();
        for bits in 0..16 {
            let rights = OrchestrationGrant {
                view: bits & 1 != 0,
                assign: bits & 2 != 0,
                manage: bits & 4 != 0,
                approve: bits & 8 != 0,
                ..Default::default()
            };
            assert_eq!(permitted(&rights, &req.action), bits & 3 == 3);
        }
        for bad in [
            json!({"close":true}),
            json!({"text":"CSV"}),
            json!({"approvePlanRevision":3}),
            json!({"images":["x".repeat(160)]}),
            json!({"revision":1}),
        ] {
            let mut request = message.clone();
            request["action"]
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert!(validate(&serde_json::from_value(request).unwrap()).is_err());
        }
    }
}
