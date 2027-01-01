//! Additional owner decisions on a single private ask_owner request.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::public::agents::forbidden;

pub const MAX_QUESTIONS: usize = 4;
const BAD: &str = "invalid_params: supply 1 to 4 questions with distinct short ids, plain text and either choices or allowText";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub allow_text: bool,
}

fn plain(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(forbidden)
}

impl Question {
    fn valid(&self) -> bool {
        let labels = &self.choices;
        (1..=32).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && plain(&self.question, 140)
            && self.detail.as_ref().is_none_or(|s| plain(s, 240))
            && (self.allow_text || !labels.is_empty())
            && (!self.multiple || labels.len() >= 2)
            && labels.len() <= 4
            && labels.iter().enumerate().all(|(i, s)| {
                plain(s, 80)
                    && s.trim() == s
                    && !labels[..i].iter().any(|v| v.eq_ignore_ascii_case(s))
            })
            && self.recommended.as_ref().is_none_or(|s| labels.contains(s))
    }
}

pub fn validate(rows: &[Question]) -> Result<(), String> {
    if !(1..=MAX_QUESTIONS).contains(&rows.len())
        || rows
            .iter()
            .enumerate()
            .any(|(i, q)| !q.valid() || rows[..i].iter().any(|p| p.id == q.id))
    {
        return Err(BAD.into());
    }
    Ok(())
}

pub fn parse(value: &Value) -> Result<Vec<Question>, String> {
    let items = value
        .as_array()
        .filter(|a| a.len() <= MAX_QUESTIONS)
        .ok_or(BAD)?;
    let mut rows = Vec::new();
    for item in items {
        if !item
            .as_object()
            .is_some_and(|map| map.values().all(|v| !v.is_null()))
        {
            return Err(BAD.into());
        }
        rows.push(serde_json::from_value(item.clone()).map_err(|_| BAD)?);
    }
    validate(&rows)?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::super::validate_task;
    use serde_json::json;

    #[test]
    fn private_rows_reject_mixed_or_unanswerable_forms_and_excesses() {
        let row = json!({"id":"a","question":"Which?","choices":["X","Y"]});
        let group = json!({"context":"Export","question":"Settings?", "questions":[row]});
        for invalid in [
            json!({"id":"wrong id"}),
            json!({"id":"a".repeat(33)}),
            json!({"answer":"X"}),
            json!({"revision":1}),
            json!({"question":"x".repeat(141)}),
            json!({"detail":"x".repeat(241)}),
            json!({"recommended":null}),
            json!({"recommended":"Z"}),
            json!({"choices":[]}),
            json!({"choices":["X","x"]}),
            json!({"choices":["X"," Y"]}),
            json!({"choices":["a","b","c","d","e"]}),
            json!({"choices":["a".repeat(81)]}),
            json!({"choices":["a"],"multiple":true}),
            json!({"multiple":1}),
            json!({"detail":"a\nb"}),
        ] {
            let mut input = group.clone();
            input["questions"][0]
                .as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(validate_task("ask_owner", input).is_err(), "{invalid}");
        }
        let mut input = group.clone();
        for bad in [
            json!([]),
            json!([row, row]),
            json!(vec![row; 5]),
            json!(null),
        ] {
            input["questions"] = bad;
            assert!(validate_task("ask_owner", input.clone()).is_err());
        }
        for field in ["choices", "recommended"] {
            let mut input = group.clone();
            input[field] = json!(["X"]);
            assert!(validate_task("ask_owner", input).is_err());
        }
        assert!(validate_task("task_update",json!({"task":1,"revision":1,"status":"needs_you","note":"test","question":"Which?","questions":[{"id":"a"}]})).is_err());
    }
}
