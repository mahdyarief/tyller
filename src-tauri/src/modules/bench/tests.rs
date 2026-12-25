use super::*;
use serde_json::json;

#[test]
fn product_identifier_is_refused() {
    assert!(guard_environment("io.github.mahdyarief.tyller", Some("1")).is_err());
    assert!(guard_environment("io.github.mahdyarief.tyller.app-lab", Some("1")).is_ok());
}

#[test]
fn isolation_must_be_declared() {
    assert!(guard_environment("io.github.mahdyarief.tyller.app-lab", None).is_err());
    assert!(guard_environment("io.github.mahdyarief.tyller.app-lab", Some("0")).is_err());
}

#[test]
fn scenario_parsing() {
    assert_eq!(parse_scenario(None), Ok(None));
    assert_eq!(parse_scenario(Some("  ")), Ok(None));
    assert_eq!(
        parse_scenario(Some(r#"{"name":"tabs"}"#)),
        Ok(Some(json!({"name": "tabs"})))
    );
    assert!(parse_scenario(Some("{nope")).is_err());
}

#[test]
fn window_actions_deserialize_with_defaults() {
    let action: WindowAction = serde_json::from_value(
        json!({"cmd": "resizeSteps", "dw": 3.0, "dh": 0.0, "count": 10, "intervalMs": 16.0}),
    )
    .unwrap();
    assert_eq!(
        action,
        WindowAction::ResizeSteps {
            dw: 3.0,
            dh: 0.0,
            count: 10,
            interval_ms: 16.0,
            live: true,
            layers_mid: false
        }
    );
    let hide: WindowAction = serde_json::from_value(json!({"cmd": "hide"})).unwrap();
    assert_eq!(
        hide,
        WindowAction::Hide {
            mode: "orderout".into()
        }
    );
    assert!(serde_json::from_value::<WindowAction>(json!({"cmd": "format-disk"})).is_err());
}
}
