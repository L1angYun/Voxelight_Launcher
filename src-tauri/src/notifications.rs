use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

fn tag(id: &str) -> Option<&str> {
    if matches!(id, "downloads" | "game") {
        return Some(id);
    }
    let (kind, thread) = id.split_once('-')?;
    (matches!(kind, "reply" | "approval")
        && matches!(thread.as_bytes().first(), Some(b'1'..=b'9'))
        && thread.parse::<u32>().is_ok())
    .then_some(kind)
}

fn logged<T, E: std::fmt::Display>(result: Result<T, E>) -> Option<T> {
    result
        .map_err(|error| eprintln!("[voxelight/notifications] Windows 通知操作失败：{error}"))
        .ok()
}

#[tauri::command]
pub fn show_notification(
    window: WebviewWindow,
    app: AppHandle,
    id: String,
    title: String,
    body: String,
) -> bool {
    let Some(tag) = tag(&id) else { return false };
    if window.label() != "main" || logged(window.is_focused()) != Some(false) {
        return false;
    }
    #[cfg(windows)]
    return logged(native::show(&app, tag, &id, &title, &body)).unwrap_or(false);
    #[cfg(not(windows))]
    false
}

#[tauri::command]
pub fn notifications_disabled(window: WebviewWindow, app: AppHandle) -> Option<bool> {
    #[cfg(windows)]
    if window.label() == "main" {
        return logged(native::disabled(&app)).flatten();
    }
    None
}

#[tauri::command]
pub fn open_notification_settings(window: WebviewWindow, app: AppHandle) {
    #[cfg(windows)]
    if window.label() == "main" {
        logged(app.opener().open_url("ms-settings:notifications", None::<&str>));
    }
}

pub fn clear(app: &AppHandle) {
    #[cfg(windows)]
    logged(native::clear(app));
}

/// Toasts live on the window thread. Take them there, then release them
/// and contact the Windows notification service on a bounded worker.
pub(crate) fn clear_on_exit(app: &AppHandle) {
    #[cfg(windows)]
    native::clear_on_exit(&app.config().identifier);
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};
    use tauri::{Emitter, Manager};
    use windows::{
        core::{Result, HSTRING},
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        Win32::Foundation::E_INVALIDARG,
        UI::Notifications::{
            NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
        },
    };

    // Synchronous commands and window events share the UI thread. Each of the
    // four tags owns only its last toast so Activated stays connected.
    thread_local! {
        static LIVE: RefCell<HashMap<String, ToastNotification>> = RefCell::default();
    }

    pub(super) fn document(title: &str, body: &str) -> Result<XmlDocument> {
        let doc = XmlDocument::new()?;
        let toast = doc.CreateElement(&"toast".into())?;
        doc.AppendChild(&toast)?;
        let visual = doc.CreateElement(&"visual".into())?;
        toast.AppendChild(&visual)?;
        let binding = doc.CreateElement(&"binding".into())?;
        binding.SetAttribute(&"template".into(), &"ToastGeneric".into())?;
        visual.AppendChild(&binding)?;
        for (value, limit) in [(title, 64), (body, 160)] {
            let value: String = value
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
                .take(limit)
                .collect();
            if value.trim().is_empty() {
                return Err(windows::core::Error::from_hresult(E_INVALIDARG));
            }
            let text = doc.CreateElement(&"text".into())?;
            text.AppendChild(&doc.CreateTextNode(&value.into())?)?;
            binding.AppendChild(&text)?;
        }
        let audio = doc.CreateElement(&"audio".into())?;
        audio.SetAttribute(&"silent".into(), &"true".into())?;
        toast.AppendChild(&audio)?;
        Ok(doc)
    }

    fn notifier(app: &AppHandle) -> Result<ToastNotifier> {
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(&app.config().identifier))
    }

    /// Windows does not know an app before its first notification, and until then it
    /// answers with an error. That is no refusal: the first one has to be shown.
    pub(super) fn refused(setting: Result<NotificationSetting>) -> Option<bool> {
        match setting {
            Ok(NotificationSetting::Enabled) => Some(false),
            Ok(
                NotificationSetting::DisabledForApplication
                | NotificationSetting::DisabledForUser
                | NotificationSetting::DisabledByGroupPolicy
                | NotificationSetting::DisabledByManifest,
            ) => Some(true),
            _ => None,
        }
    }

    pub(super) fn disabled(app: &AppHandle) -> Result<Option<bool>> {
        Ok(refused(notifier(app)?.Setting()))
    }

    pub(super) fn show(app: &AppHandle, tag: &str, id: &str, title: &str, body: &str) -> Result<bool> {
        let notifier = notifier(app)?;
        if refused(notifier.Setting()) == Some(true) {
            eprintln!("[voxelight/notifications] Windows 已禁用通知。");
            return Ok(false);
        }
        let toast = ToastNotification::CreateToastNotification(&document(title, body)?)?;
        toast.SetTag(&tag.into())?;
        let handle = app.clone();
        let id = id.to_owned();
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            if let Some(window) = handle.get_webview_window("main") {
                if logged(window.is_minimized()) == Some(true) {
                    logged(window.unminimize());
                }
                logged(window.show());
                logged(window.set_focus());
                logged(window.emit("launcher://notification", &id));
            }
            Ok(())
        }))?;
        toast.Failed(&TypedEventHandler::new(|_, _| {
            eprintln!("[voxelight/notifications] Windows 未能显示通知。");
            Ok(())
        }))?;
        notifier.Show(&toast)?;
        LIVE.with_borrow_mut(|live| live.insert(tag.to_owned(), toast));
        Ok(true)
    }

    pub(super) fn clear_on_exit(identifier: &str) {
        #[link(name = "runtimeobject")]
        unsafe extern "system" {
            fn RoInitialize(kind: i32) -> i32;
            fn RoUninitialize();
        }
        let live = LIVE.take();
        let id = identifier.to_owned();
        crate::exit_timing::bounded(std::time::Duration::from_millis(250), move || {
            // This is a fresh worker. Balance both S_OK and S_FALSE on it.
            if unsafe { RoInitialize(1) } >= 0 { // RO_INIT_MULTITHREADED
                drop(live);
                logged(ToastNotificationManager::History().and_then(|history| history.ClearWithId(&HSTRING::from(id))));
                unsafe { RoUninitialize() };
            }
        });
    }

    pub(super) fn clear(app: &AppHandle) -> Result<()> {
        LIVE.with_borrow_mut(|live| live.clear());
        ToastNotificationManager::History()?.ClearWithId(&HSTRING::from(&app.config().identifier))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_ids_map_to_a_bounded_set_of_tags() {
        for id in ["downloads", "game", "reply-1", "approval-123"] {
            assert_eq!(tag(id), Some(id.split('-').next().unwrap()));
        }
        for id in [
            "",
            "downloads-1",
            "reply-0",
            "reply-01",
            "reply-+2",
            "reply-4294967296",
            "approval-1\n",
            "Aurora",
        ] {
            assert_eq!(tag(id), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn an_app_windows_has_not_met_yet_may_show_its_first_notification() {
        use windows::{core::Error, Win32::Foundation::ERROR_NOT_FOUND, UI::Notifications::NotificationSetting};
        let unknown = Err(Error::from_hresult(ERROR_NOT_FOUND.to_hresult()));
        assert_eq!(native::refused(unknown), None);
        assert_eq!(native::refused(Ok(NotificationSetting::Enabled)), Some(false));
        assert_eq!(native::refused(Ok(NotificationSetting::DisabledForApplication)), Some(true));
        assert_eq!(native::refused(Ok(NotificationSetting::DisabledForUser)), Some(true));
    }

    #[cfg(windows)]
    #[test]
    fn silent_dom_keeps_text_literal_and_bounds_unicode() -> windows::core::Result<()> {
        let doc = native::document("Aurora <&\"'\n\u{1}🚀", &"🚀".repeat(300))?;
        let texts = doc.SelectNodes(&"/toast/visual/binding[@template='ToastGeneric']/text".into())?;
        assert_eq!(texts.Length()?, 2);
        assert_eq!(texts.Item(0)?.InnerText()?.to_string(), "Aurora <&\"'🚀");
        assert_eq!(texts.Item(1)?.InnerText()?.to_string(), "🚀".repeat(160));
        assert_eq!(
            doc.SelectNodes(&"/toast/audio[@silent='true']".into())?
                .Length()?,
            1
        );
        let xml = doc.GetXml()?.to_string();
        assert!(xml.contains("&lt;&amp;"));
        let doc = native::document(&"a".repeat(100), "Aurora")?;
        assert_eq!(doc.SelectSingleNode(&"//text[1]".into())?.InnerText()?.len(), 64);
        Ok(())
    }
}
