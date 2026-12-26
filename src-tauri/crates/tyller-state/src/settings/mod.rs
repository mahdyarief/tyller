//! Settings shared by the webviews and the flat tyller-settings.json store.

mod agents;
mod types;

use std::collections::{BTreeMap, BTreeSet};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{Map, Value};
use specta::Type;

use crate::shortcuts::{load_shortcuts, parse_shortcuts, ShortcutBindings};

pub use agents::*;
pub use types::*;

pub const SCHEMA_VERSION: u32 = 1;
pub type FieldErrors = BTreeMap<String, String>;

/// Keep the raw values until validation so one malformed field does not hide
/// errors in other fields, and explicit nulls remain distinct from omissions.
#[derive(Debug, Type)]
#[specta(type = SettingsPatchFields)]
pub struct SettingsPatch(pub Map<String, Value>);

impl<'de> Deserialize<'de> for SettingsPatch {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Map::deserialize(deserializer).map(Self)
    }
}

macro_rules! settings {
    ($($field:ident : $ty:ty = $default:expr => $key:literal
       $(, patch = $patch:expr)? $(, disk = $disk:expr)? $(, wire = $wire:ty)?
       $(, edit = $edit:path)?;)+) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Type)]
        pub struct Settings {
            #[serde(rename = "schemaVersion")]
            pub schema_version: u32,
            $(
                #[serde(rename = $key)]
                pub $field: $ty,
            )+
            #[serde(flatten)]
            #[specta(skip)]
            extras: Map<String, Value>,
        }

        // Specta's view of the patch. Serde decodes SettingsPatch above.
        #[derive(Serialize, Type)]
        struct SettingsPatchFields {
            $(
                #[serde(rename = $key)]
                #[specta(optional)]
                $(#[specta(type = $wire)])?
                $field: $ty,
            )+
        }

        impl Default for Settings {
            fn default() -> Self {
                Self {
                    schema_version: SCHEMA_VERSION,
                    $($field: $default,)+
                    extras: Map::new(),
                }
            }
        }

        impl Settings {
            pub const KEYS: &'static [&'static str] = &[$($key,)+];

            pub fn from_store(mut fields: Map<String, Value>) -> Self {
                let mut settings = Self::default();
                let version = fields.remove("schemaVersion")
                    .and_then(|value| from_value::<u32>(value).ok())
                    .unwrap_or_default();
                settings.schema_version = version.max(SCHEMA_VERSION);

                if fields.get("showHidden").is_none_or(Value::is_null) {
                    if let Some(value) = fields.get("showHiddenDirectories").cloned() {
                        fields.insert("showHidden".into(), value);
                    }
                }

                $(
                    if let Some(value) = fields.remove($key) {
                        if let Ok(value) = settings!(@parse value $(, $disk)?) {
                            settings.$field = value;
                        }
                    }
                )+

                settings.extras = fields;
                settings
            }

            pub fn apply_patch(&mut self, patch: Map<String, Value>) -> Result<(), FieldErrors> {
                let mut candidate = self.clone();
                let mut errors = FieldErrors::new();
                for (key, value) in patch {
                    let result = match key.as_str() {
                        $(
                            $key => settings!(@patch value, &self.$field $(, $patch)? $(, edit = $edit)?)
                                .map(|value| candidate.$field = value),
                        )+
                        _ => Err("Unknown setting".into()),
                    };
                    if let Err(error) = result {
                        errors.insert(key, error);
                    }
                }

                if errors.is_empty() {
                    *self = candidate;
                    Ok(())
                } else {
                    Err(errors)
                }
            }

            pub fn reset(&mut self, keys: &[String]) -> Result<(), FieldErrors> {
                let errors: FieldErrors = keys.iter()
                    .filter(|key| !Self::KEYS.contains(&key.as_str()))
                    .map(|key| (key.clone(), "Unknown setting".into()))
                    .collect();
                if !errors.is_empty() {
                    return Err(errors);
                }

                let keys: BTreeSet<_> = keys.iter().map(String::as_str).collect();
                let defaults = Self::default();
                $(
                    if keys.contains($key) {
                        self.$field = defaults.$field;
                    }
                )+
                Ok(())
            }
        }
    };

    (@patch $value:ident, $previous:expr, edit = $edit:path) => { $edit(&$value, $previous) };
    (@patch $value:ident, $previous:expr $(, $parser:expr)?) => {
        settings!(@parse $value $(, $parser)?)
    };
    (@parse $value:ident) => { from_value($value) };
    (@parse $value:ident, $parser:expr) => { ($parser)($value) };
}

settings! {
    theme: ThemePref = ThemePref::System => "theme";
    theme_id: String = "tyller-default".into() => "themeId";
    background_kind: BackgroundKind = BackgroundKind::None => "backgroundKind";
    background_image_id: Option<String> = None => "backgroundImageId";
    background_opacity: f64 = 0.5 => "backgroundOpacity",
        patch = number::<0, 1>, disk = load_opacity, wire = specta_typescript::Number;
    background_blur: i32 = 0 => "backgroundBlur",
        patch = integer::<0, 64>, disk = load_blur;
    window_vibrancy: bool = false => "windowVibrancy";
    editor_theme: EditorTheme = EditorTheme::Auto => "editorTheme";
    editor_font_size: i32 = 13 => "editorFontSize",
        patch = integer::<8, 32>, disk = clamp_integer::<8, 32>;
    autostart: bool = false => "autostart";
    restore_window_state: bool = true => "restoreWindowState";
    vim_mode: bool = false => "vimMode";
    editor_word_wrap: bool = true => "editorWordWrap";
    editor_word_wrap_column: i32 = 80 => "editorWordWrapColumn",
        patch = integer::<20, 500>, disk = clamp_integer::<20, 500>;
    show_hidden: bool = false => "showHidden";
    explorer_git_decorations: bool = true => "explorerGitDecorations";
    terminal_renderer: TerminalRenderer = TerminalRenderer::Auto => "terminalRenderer";
    terminal_screen_reader: bool = false => "terminalScreenReader";
    terminal_cursor_blink: bool = false => "terminalCursorBlink";
    terminal_cursor_style: TerminalCursorStyle = TerminalCursorStyle::Bar => "terminalCursorStyle";
    terminal_font_family: String = String::new() => "terminalFontFamily", patch = trimmed;
    terminal_font_weight: TerminalFontWeight = TerminalFontWeight::Normal => "terminalFontWeight",
        disk = |value| from_value(Value::String(trimmed(value)?));
    terminal_shell: String = String::new() => "terminalShell", patch = trimmed;
    smart_copy_paste: bool = true => "smartCopyPaste";
    terminal_paste_without_prompt: bool = true => "terminalPasteWithoutPrompt";
    terminal_letter_spacing: f64 = 0.0 => "terminalLetterSpacing", patch = whole_number::<-10, 10>, wire = specta_typescript::Number;
    terminal_font_size: f64 = 14.0 => "terminalFontSize", patch = whole_number::<8, 32>, wire = specta_typescript::Number;
    terminal_scrollback: i32 = 2000 => "terminalScrollback",
        patch = integer::<200, 50_000>, disk = clamp_integer::<200, 50_000>;
    terminal_scroll_speed: f64 = 1.0 => "terminalScrollSpeed",
        patch = scaled_number::<10, 1000, 100>, disk = clamp_number::<10, 1000, 100>, wire = specta_typescript::Number;
    terminal_mac_option_as_alt: MacOptionAsAlt = MacOptionAsAlt::Off => "terminalMacOptionAsAlt";
    auto_approve_worker_requests: bool = false => "autoApproveWorkerRequests";
    auto_remove_worker_worktrees: bool = true => "autoRemoveWorkerWorktrees";
    confirm_close_running_terminal: bool = true => "confirmCloseRunningTerminal";
    terminal_resume_agents: bool = true => "terminalResumeAgents";
    terminal_host: bool = false => "terminalHost";
    last_wsl_distro: Option<String> = None => "lastWslDistro";
    zoom_level: f64 = 1.0 => "zoomLevel", patch = scaled_number::<50, 200, 100>, wire = specta_typescript::Number;
    agent_notifications: bool = true => "agentNotifications";
    agent_notification_sound: bool = true => "agentNotificationSound";
    welcome_seen: bool = false => "welcomeSeen";
    agent_launch_commands: AgentLaunchCommands = AgentLaunchCommands::default() => "agentLaunchCommands",
        patch = |value| from_value::<AgentLaunchCommands>(value)?.validate(),
        disk = |value| Ok::<_, String>(AgentLaunchCommands::load(&value));
    cli_agents: CliAgents = CliAgents::default() => "cliAgents",
        disk = |value| Ok::<_, String>(CliAgents::load(&value)), wire = CliAgentsPatch,
        edit = CliAgents::patch;
    default_workspace_env: String = "local".into() => "defaultWorkspaceEnv", patch = workspace_env;
    shortcuts: ShortcutBindings = ShortcutBindings::new() => "shortcuts",
        disk = |value| Ok::<_, String>(load_shortcuts(&value)), edit = parse_shortcuts;
    editor_auto_save: bool = false => "editorAutoSave";
    editor_auto_save_delay: i32 = 1000 => "editorAutoSaveDelay",
        patch = integer::<100, 60_000>, disk = clamp_integer::<100, 60_000>;
    editor_format_on_save: bool = false => "editorFormatOnSave";
    editor_formatter: EditorFormatter = EditorFormatter::Lsp => "editorFormatter";
    editor_formatter_by_lang: BTreeMap<String, EditorFormatter> = BTreeMap::new() => "editorFormatterByLang",
        disk = load_dictionary;
    editor_custom_format_command: String = String::new() => "editorCustomFormatCommand";
    lsp_activation: BTreeMap<String, LspActivation> = BTreeMap::new() => "lspActivation", disk = load_dictionary;
    lsp_custom_servers: Vec<LspCustomServer> = Vec::new() => "lspCustomServers",
        patch = lsp_custom_servers, disk = load_list;
}

fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn trimmed(value: Value) -> Result<String, String> {
    from_value::<String>(value).map(|value| value.trim().to_owned())
}

fn number<const MIN: i32, const MAX: i32>(value: Value) -> Result<f64, String> {
    scaled_number::<MIN, MAX, 1>(value)
}

fn scaled_number<const MIN: i32, const MAX: i32, const SCALE: i32>(
    value: Value,
) -> Result<f64, String> {
    let value = from_value::<f64>(value)?;
    let min = f64::from(MIN) / f64::from(SCALE);
    let max = f64::from(MAX) / f64::from(SCALE);
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(format!("Expected a number from {min} to {max}"))
    }
}

fn whole_number<const MIN: i32, const MAX: i32>(value: Value) -> Result<f64, String> {
    let value = number::<MIN, MAX>(value)?;
    if value.fract() == 0.0 {
        Ok(value)
    } else {
        Err("Expected a whole number".into())
    }
}

fn integer<const MIN: i32, const MAX: i32>(value: Value) -> Result<i32, String> {
    whole_number::<MIN, MAX>(value).map(|value| value as i32)
}

fn clamp_integer<const MIN: i32, const MAX: i32>(value: Value) -> Result<i32, String> {
    let value = from_value::<f64>(value)?;
    Ok(value.clamp(f64::from(MIN), f64::from(MAX)).round() as i32)
}

fn clamp_number<const MIN: i32, const MAX: i32, const SCALE: i32>(
    value: Value,
) -> Result<f64, String> {
    let value = from_value::<f64>(value)?;
    let scale = f64::from(SCALE);
    let clamped = value.clamp(f64::from(MIN) / scale, f64::from(MAX) / scale);
    if SCALE == 1 {
        Ok(clamped)
    } else {
        Ok((clamped * scale).round() / scale)
    }
}

fn load_opacity(value: Value) -> Result<f64, String> {
    if value.is_null() {
        return from_value(value);
    }
    Ok(clamp_number::<0, 1, 1>(value).unwrap_or(0.7))
}

fn load_blur(value: Value) -> Result<i32, String> {
    if value.is_null() {
        return from_value(value);
    }
    Ok(clamp_integer::<0, 64>(value).unwrap_or(16))
}

fn load_list<T: DeserializeOwned>(value: Value) -> Result<Vec<T>, String> {
    Ok(from_value::<Vec<Value>>(value)?
        .into_iter()
        .filter_map(|value| from_value(value).ok())
        .collect())
}

fn load_dictionary<T: DeserializeOwned>(value: Value) -> Result<BTreeMap<String, T>, String> {
    Ok(from_value::<Map<String, Value>>(value)?
        .into_iter()
        .filter_map(|(key, value)| from_value(value).ok().map(|value| (key, value)))
        .collect())
}

fn lsp_custom_servers(value: Value) -> Result<Vec<LspCustomServer>, String> {
    let servers = from_value::<Vec<LspCustomServer>>(value)?;
    let mut ids = BTreeSet::new();
    for server in &servers {
        if server.id.trim().is_empty() || !ids.insert(&server.id) {
            return Err("Custom language server IDs must be unique and nonempty".into());
        }
        if server.name.trim().is_empty()
            || server.command.trim().is_empty()
            || server.languages.is_empty()
            || server
                .languages
                .iter()
                .any(|(key, value)| key.trim().is_empty() || value.trim().is_empty())
        {
            return Err(format!(
                "Language server {} requires a name, command, and language mapping",
                server.id
            ));
        }
    }
    Ok(servers)
}

fn workspace_env(value: Value) -> Result<String, String> {
    let value = from_value::<String>(value)?;
    if value == "local"
        || value
            .strip_prefix("wsl:")
            .is_some_and(|name| !name.trim().is_empty())
    {
        Ok(value)
    } else {
        Err("Expected local or wsl:<distribution>".into())
    }
}

#[cfg(test)]
mod tests;
