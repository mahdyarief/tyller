use super::super::instructions::Slot;

/// The text replaces the provider's coding prompt. AGENTS.md and tools stay.
pub(in super::super) static SLOT: Slot = Slot::Agent(
    "OPENCODE_CONFIG_CONTENT",
    |name, text| serde_json::json!({"agents":{name:{"mode":"primary","system":text}}}),
);
pub(in super::super) static TRAITS: super::Traits = super::PLAIN;
