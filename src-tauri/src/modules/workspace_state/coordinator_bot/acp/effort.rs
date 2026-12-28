use super::super::effort::{levels, REFUSED};
use super::*;

fn option(result: &Value) -> Option<&Value> {
    result["configOptions"]
        .as_array()?
        .iter()
        .filter(|row| {
            let Some(id) = row["id"].as_str().filter(|id| id.len() <= 64) else {
                return false;
            };
            let key = id.to_ascii_lowercase().replace(['-', '_'], "");
            (row["category"] == "thought_level"
                || matches!(
                    key.as_str(),
                    "effort"
                        | "reasoning"
                        | "reasoningeffort"
                        | "thinkinglevel"
                        | "thinking"
                        | "thinkingeffort"
                ))
                && id != "model"
                && row["type"] == "select"
        })
        .max_by_key(|row| choices(row).0.len())
}

fn choices(row: &Value) -> (Vec<String>, Option<String>) {
    levels(
        row["options"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|o| {
                o["options"]
                    .as_array()
                    .map_or(std::slice::from_ref(o), Vec::as_slice)
            })
            .filter_map(|o| o["value"].as_str()),
        &row["currentValue"],
    )
}

impl Session {
    pub(super) fn advertised(&mut self, r: &Value, id: &Value) {
        if let Some(model) = self.models.iter_mut().find(|m| id == m.id.as_str()) {
            model.probe = false;
            (model.efforts, model.default_effort) = option(r).map(choices).unwrap_or_default();
        }
    }

    pub(super) fn apply_effort(&mut self, r: &Value) -> Result<bool, String> {
        let Some(level) = self.prompt.as_ref().and_then(|p| p.effort.as_ref()) else {
            return Ok(false);
        };
        let row = option(r).ok_or(REFUSED)?;
        if self.phase == Phase::Effort {
            if row["currentValue"] != *level {
                return Err(REFUSED.into());
            }
            return Ok(false);
        }
        if !choices(row).0.contains(level) {
            return Err(REFUSED.into());
        }
        self.send(
            Phase::Effort,
            "session/set_config_option",
            json!({"sessionId":self.session,"configId":row["id"],"value":level}),
        )?;
        Ok(true)
    }
}
