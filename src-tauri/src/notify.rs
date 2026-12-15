//! Desktop notifications shown on behalf of MCP clients.

pub const TITLE_LIMIT: usize = 100;
pub const MESSAGE_LIMIT: usize = 1000;

/// Registered by the NSIS installer on the Start Menu shortcut.
#[cfg(windows)]
const APP_ID: &str = "dev.toarur.atlas-cue";

pub fn validate(title: &str, message: &str) -> Result<(), String> {
    let within = |text: &str, limit| {
        !text.trim().is_empty() && text.chars().count() <= limit
    };
    if !within(title, TITLE_LIMIT) {
        return Err(format!("title must be 1-{TITLE_LIMIT} non-blank characters"));
    }
    if !within(message, MESSAGE_LIMIT) {
        return Err(format!("message must be 1-{MESSAGE_LIMIT} non-blank characters"));
    }
    Ok(())
}

#[cfg(windows)]
pub fn show(title: &str, message: &str) -> Result<(), String> {
    use windows::{
        core::HSTRING,
        UI::Notifications::{ToastNotification, ToastNotificationManager, ToastTemplateType},
    };

    let fail = |error: windows::core::Error| format!("Could not show notification: {error}");
    // Text nodes keep the content literal, so no XML escaping is needed.
    let xml = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)
        .map_err(fail)?;
    let nodes = xml.GetElementsByTagName(&HSTRING::from("text")).map_err(fail)?;
    for (index, text) in [title, message].into_iter().enumerate() {
        let node = nodes.Item(index as u32).map_err(fail)?;
        let content = xml.CreateTextNode(&HSTRING::from(text)).map_err(fail)?;
        node.AppendChild(&content).map_err(fail)?;
    }
    register_app_id();
    let toast = ToastNotification::CreateToastNotification(&xml).map_err(fail)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
        .and_then(|notifier| notifier.Show(&toast))
        .map_err(fail)
}

/// Without the installer's shortcut, Windows drops toasts from an unknown app ID.
/// Registering the ID under HKCU lets portable and development builds notify too.
#[cfg(windows)]
fn register_app_id() {
    use windows::{
        core::{w, HSTRING},
        Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
        },
    };

    let path = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
    let mut key = HKEY::default();
    // SAFETY: every pointer refers to a live local value for the duration of the call.
    unsafe {
        let created = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &path,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut key,
            None,
        );
        if created.is_err() {
            return;
        }
        let name = w!("DisplayName");
        if RegQueryValueExW(key, name, None, None, None, None).is_err() {
            let value: Vec<u8> = "atlas-cue\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let _ = RegSetValueExW(key, name, None, REG_SZ, Some(&value));
        }
        let _ = RegCloseKey(key);
    }
}

#[cfg(not(windows))]
pub fn show(_title: &str, _message: &str) -> Result<(), String> {
    Err("Desktop notifications are only supported on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_blank_and_overlong_text() {
        assert!(validate("Done", "Build finished").is_ok());
        assert!(validate(" ", "x").is_err());
        assert!(validate("x", "").is_err());
        assert!(validate(&"あ".repeat(TITLE_LIMIT), "x").is_ok());
        assert!(validate(&"あ".repeat(TITLE_LIMIT + 1), "x").is_err());
        assert!(validate("x", &"a".repeat(MESSAGE_LIMIT + 1)).is_err());
    }
}
