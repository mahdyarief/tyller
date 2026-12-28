use super::*;

impl Session {
    // Never execute a client operation, including during initialization or
    // cancellation. Reply on the engine's request id, independent of our phase.
    pub(super) fn refuse_request(&mut self, request: &Value) -> Result<Option<Event>, String> {
        let id = &request["id"];
        if !request["method"].is_string() || !(id.is_string() || id.is_number() || id.is_null()) {
            self.io.send(json!({"jsonrpc":"2.0","id":null,
                "error":{"code":-32600,"message":"Invalid Request"}}))?;
            return Ok(None);
        }
        let response = if request["method"] == "session/request_permission" {
            let outcome = permission(
                &request["params"],
                self.io.full
                    && self.phase == Phase::Prompt
                    && request["params"]["sessionId"] == self.session,
            );
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
        } else {
            json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32601,"message":"Method not found"}})
        };
        self.io.send(response)?;
        Ok(None)
    }
}

pub(super) fn bypass(r: &Value) -> Option<&str> {
    r["modes"]["availableModes"]
        .as_array()?
        .iter()
        .filter_map(|row| row["id"].as_str())
        .find(|id| {
            matches!(
                *id,
                "bypassPermissions" | "bypass" | "yolo" | "full-access" | "allow-all"
            )
        })
}

fn permission(params: &Value, full: bool) -> Value {
    if full {
        if let Some(options) = params["options"].as_array() {
            for kind in ["allow_once", "allow_always"] {
                if let Some(id) = options
                    .iter()
                    .find(|o| o["kind"] == kind)
                    .and_then(|o| o["optionId"].as_str())
                {
                    return json!({"outcome":"selected","optionId":id});
                }
            }
        }
    }
    json!({"outcome":"cancelled"})
}

#[test]
fn permission_is_scoped_and_prefers_once() {
    let options = json!({"options":[{"kind":"allow_always","optionId":"all"},{"kind":"allow_once","optionId":"once"}]});
    assert_eq!(permission(&options, false)["outcome"], "cancelled");
    assert_eq!(permission(&options, true)["optionId"], "once");
    assert_eq!(permission(&json!({}), true)["outcome"], "cancelled");
}
