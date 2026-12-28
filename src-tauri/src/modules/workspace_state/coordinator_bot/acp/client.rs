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
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
        } else {
            json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32601,"message":"Method not found"}})
        };
        self.io.send(response)?;
        Ok(None)
    }
}
