use super::*;
impl WorkNotice {
    /// How the person hears about it when nobody looks at it.
    pub fn effect(
        &self,
        focus: NotificationFocus,
        settings: NotificationSettings,
    ) -> NotificationEffect {
        let delivery = if focus.focused && focus.visible {
            NotificationDelivery::Bell
        } else if focus.focused {
            NotificationDelivery::Toast
        } else {
            NotificationDelivery::Native
        };
        NotificationEffect {
            notification: AgentNotification {
                target: NotificationTarget {
                    source: AgentSource::Work,
                    agent: self.provider.clone().unwrap_or_default(),
                    kind: self.kind,
                    tab_id: None,
                    leaf_id: 0,
                },
                id: self.id.clone(),
                at: self.at,
                read: self.read,
                group: self.group,
                muted: false,
                title: format!("{} · {}", self.label, self.space_name),
                body: Some(self.title.clone()),
            },
            delivery,
            sound: settings.sound && delivery != NotificationDelivery::Bell,
        }
    }
}
