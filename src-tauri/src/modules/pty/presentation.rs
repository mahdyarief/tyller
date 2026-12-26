//! The presentation class as the frontend reports it (`pty_set_presentation`).
//! What each class means for delivery lives in
//! [`tyller_pty_core::presentation`].

use serde::Deserialize;

// The core's enum, declared again because the core has no `specta` for the
// generated bindings.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PresentationClass {
    /// Visible and the active pane: the user is typing here.
    #[default]
    Focused,
    /// Visible in a split but not the active pane.
    Visible,
    /// In a hidden tab or otherwise off screen.
    Hidden,
    /// The window is occluded, minimised, or the machine is asleep.
    Occluded,
}

impl PresentationClass {
    pub(super) fn is_visible(self) -> bool {
        matches!(self, Self::Focused | Self::Visible)
    }

    /// Lower is served first when a response runs out of room.
    pub(super) fn priority(self) -> u8 {
        tyller_pty_core::presentation::PresentationClass::from(self).priority()
    }
}

impl From<PresentationClass> for tyller_pty_core::presentation::PresentationClass {
    fn from(class: PresentationClass) -> Self {
        match class {
            PresentationClass::Focused => Self::Focused,
            PresentationClass::Visible => Self::Visible,
            PresentationClass::Hidden => Self::Hidden,
            PresentationClass::Occluded => Self::Occluded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_deserialize_from_the_frontend_names() {
        for (name, class) in [
            ("focused", PresentationClass::Focused),
            ("visible", PresentationClass::Visible),
            ("hidden", PresentationClass::Hidden),
            ("occluded", PresentationClass::Occluded),
        ] {
            let parsed: PresentationClass = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert_eq!(parsed, class);
        }
        assert!(serde_json::from_str::<PresentationClass>("\"bogus\"").is_err());
    }
}
