//! CommandCode has no field for developer instructions. Its mods can extend the
//! system prompt.
#[cfg(test)]
use super::super::ChatEngine;
use super::super::{instructions::Slot, ImageSupport};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

pub(in super::super) static SLOT: Slot = Slot::Module("--mod", include_str!("commandcode.mjs"));
pub(in super::super) static TRAITS: super::Traits = super::PLAIN;

#[derive(Default)]
pub(super) struct Inputs(HashMap<String, bool>);

impl Inputs {
    pub(super) fn load(cwd: &str) -> Self {
        // Only this engine's supervisor writes it, outside the mounted workspace.
        let rows = Path::new(cwd)
            .parent()
            .and_then(|root| std::fs::read(root.join("commandcode-images.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self(rows.unwrap_or_default())
    }

    pub(super) fn support(&self, id: &str, option: &Value) -> ImageSupport {
        match ImageSupport::advertised(option) {
            ImageSupport::Unknown => match self.0.get(id) {
                Some(true) => ImageSupport::Supported,
                Some(false) => ImageSupport::Unsupported,
                None => ImageSupport::Unknown,
            },
            explicit => explicit,
        }
    }
}

#[test]
fn missing_input_types_do_not_imply_vision_or_deny_unknown_free_models() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("commandcode-images.json"),
        r#"{"stealth/glyph-cluster:free":false,"demo/vision":true}"#,
    )
    .unwrap();
    let config = json!({"options":[{"value":"stealth/glyph-cluster:free"},{"value":"demo/vision"},{"value":"demo/other:free"}]});
    let cwd = dir.path().join("work");
    let rows = super::catalog(ChatEngine::CommandCode, &config, cwd.to_str().unwrap()).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.images).collect::<Vec<_>>(),
        [
            ImageSupport::Unsupported,
            ImageSupport::Supported,
            ImageSupport::Unknown
        ]
    );
}

#[test]
fn text_only_catalog_blocks_before_the_peer_receives_an_image() {
    use super::{tests::FIXTURE, Session, Stream};
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(
        dir.path().join("commandcode-images.json"),
        r#"{"stealth/glyph-cluster:free":false}"#,
    )
    .unwrap();
    let model = "stealth/glyph-cluster:free";
    let script = FIXTURE.replace("opencode/example", model);
    let mut cmd = std::process::Command::new("/usr/bin/python3");
    cmd.current_dir(work).args(["-I", "-c", &script, "image"]);
    let mut session = Session::open(
        ChatEngine::CommandCode,
        cmd,
        None,
        Some(dir),
        Some(model.into()),
        Some(super::super::engine::Prompt::fixture("hello")),
    )
    .unwrap();
    assert!(
        matches!(session.next(std::time::Duration::from_secs(3)), Err(e) if e == "images_unsupported")
    );
}
