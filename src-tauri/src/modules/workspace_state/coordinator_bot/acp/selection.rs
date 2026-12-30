use super::*;
pub(super) fn model_config(result: &Value) -> Result<&Value, String> {
    result["configOptions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == "model"))
        .ok_or_else(|| STALE.into())
}

#[cfg(test)]
pub(super) fn catalog(
    engine: ChatEngine,
    config: &Value,
    cwd: &str,
) -> Result<Vec<ChatModel>, String> {
    catalog_for(engine, config, cwd, false)
}
fn catalog_for(
    engine: ChatEngine,
    config: &Value,
    cwd: &str,
    full: bool,
) -> Result<Vec<ChatModel>, String> {
    let mut rows = Vec::new();
    let inputs = if full {
        Default::default()
    } else {
        commandcode::Inputs::load(cwd)
    };
    let options = config["options"].as_array().ok_or(STALE)?;
    // Every isolated launch gets a fresh host-only catalogue, including queued turns.
    let gateway = traits(engine).gateway.as_ref();
    let free = if let Some(gateway) = gateway.filter(|_| !full) {
        let root = std::path::Path::new(cwd).parent().ok_or(STALE)?;
        let bytes = std::fs::read(root.join(gateway.free)).map_err(|_| STALE)?;
        serde_json::from_slice::<std::collections::HashSet<String>>(&bytes).map_err(|_| STALE)?
    } else {
        Default::default()
    };
    for option in options {
        if rows.len() == 150 {
            break;
        }
        let Some(id) = option["value"]
            .as_str()
            .filter(|id| registry::models::valid(engine, id))
        else {
            continue;
        };
        if !full && gateway.is_some() && !free.contains(id) {
            continue;
        }
        if !rows.iter().any(|m: &ChatModel| m.id == id) {
            rows.push(ChatModel {
                probe: true,
                efforts: vec![],
                default_effort: None,
                images: inputs.support(id, option),
                default_model: match gateway {
                    Some(gateway) => id == gateway.default_model,
                    None => config["currentValue"] == id,
                },
                id: id.into(),
                label: id
                    .strip_prefix(engine.id())
                    .and_then(|s| s.strip_prefix('/'))
                    .unwrap_or(id)
                    .into(),
            });
        }
    }
    if rows.is_empty() {
        return Err(STALE.into());
    }
    Ok(rows)
}

impl Session {
    pub(super) fn select(&mut self, r: &Value) -> Result<Option<Event>, String> {
        let config = model_config(r)?;
        self.models = catalog_for(self.engine, config, &self.cwd, self.io.full)?;
        self.advertised(r, &config["currentValue"]);
        if !self.image_capable {
            for row in &mut self.models {
                row.images = super::super::ImageSupport::Unsupported;
            }
        }
        if self.prompt.is_none() && self.model.is_none() {
            self.phase = Phase::Done;
            return Ok(None);
        }
        let id = self
            .model
            .as_deref()
            .or_else(|| match &traits(self.engine).gateway {
                Some(gateway) => Some(gateway.default_model),
                None => config["currentValue"].as_str(),
            })
            .ok_or(STALE)?;
        if !self.models.iter().any(|m| m.id == id) {
            return Err(STALE.into());
        }
        if self.prompt.as_ref().is_some_and(|p| !p.images.is_empty())
            && self
                .models
                .iter()
                .any(|m| m.id == id && m.images == super::super::ImageSupport::Unsupported)
        {
            return Err("images_unsupported".into());
        }
        self.model = Some(id.into());
        self.send(
            Phase::Select,
            "session/set_config_option",
            json!({"sessionId":self.session,"configId":"model","value":self.model}),
        )?;
        Ok(None)
    }
}
