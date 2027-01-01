use super::super::instructions::Slot;

/// Kilo keeps the configuration of OpenCode 1.
pub(in super::super) static SLOT: Slot = Slot::Agent(
    "KILO_CONFIG_CONTENT",
    |name, text| serde_json::json!({"agent":{name:{"mode":"primary","prompt":text}}}),
);
pub(in super::super) static TRAITS: super::Traits = super::Traits {
    gateway: Some(super::Gateway {
        default_model: "kilo/kilo-auto/free",
        free: "kilo-free.json",
    }),
    ..super::PLAIN
};
