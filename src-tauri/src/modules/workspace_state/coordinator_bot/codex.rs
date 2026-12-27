use super::engine::{Adapter, Start, Stream};

pub struct Codex;

impl Adapter for Codex {
    fn start(&self, _request: Start) -> Result<Box<dyn Stream>, String> {
        Err("Codex app-server adapter unimplemented".into())
    }
}
