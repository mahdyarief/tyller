use super::super::instructions::Slot;

pub(in super::super) static SLOT: Slot = Slot::Meta("antigravity");
pub(in super::super) static TRAITS: super::Traits = super::Traits {
    full_args: &["--dangerously-skip-permissions"],
    ..super::PLAIN
};
